//! Writes to a pipe on its own thread, so that a reader that stops reading can
//! never hold up capture or cancellation.
//!
//! What is waiting to be written is bounded. When the owner gives up on a
//! blocked reader, the thread stays behind in its write until the reader goes
//! away or the process ends.

use std::collections::VecDeque;
use std::io::{ErrorKind, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};

/// Longest wait for a reader that takes nothing.
const STALL_LIMIT: Duration = Duration::from_secs(5);
/// How often a waiting owner looks at its cancellation token.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Whether anyone still reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    Open,
    /// It closed its end, the usual way to say that it has enough.
    Gone,
}

struct Item {
    bytes: Vec<u8>,
    /// May be dropped to make room for something newer.
    replaceable: bool,
}

#[derive(Default)]
struct State {
    queue: VecDeque<Item>,
    /// Bytes in the queue and in the write under way.
    waiting: usize,
    closed: bool,
    ended: Option<std::io::Result<()>>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, limit: Duration) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, limit)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }
}

/// The owner's end.
pub struct Pump {
    shared: Arc<Shared>,
    /// Most bytes that may wait. A single larger item is still taken.
    limit: usize,
}

impl Pump {
    pub fn start(mut writer: impl Write + Send + 'static, limit: usize) -> Result<Pump> {
        let shared = Arc::new(Shared::default());
        let theirs = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("hear-output".to_owned())
            .spawn(move || {
                let result = write_all(&theirs, &mut writer);
                let mut state = theirs.lock();
                state.ended = Some(result);
                state.queue.clear();
                theirs.changed.notify_all();
            })
            .map_err(|error| HearError::io("Cannot start the output thread", &error))?;
        Ok(Pump { shared, limit })
    }

    /// Queues `bytes` in order, waiting for room up to 5 s.
    pub fn send(&self, bytes: Vec<u8>, cancel: &CancelToken) -> Result<Reader> {
        let started = Instant::now();
        let mut state = self.shared.lock();
        loop {
            if let Some(result) = &state.ended {
                return reader(result);
            }
            if state.waiting == 0 || state.waiting + bytes.len() <= self.limit {
                self.enqueue(&mut state, bytes, false);
                return Ok(Reader::Open);
            }
            if cancel.is_cancelled() {
                return Err(HearError::new(ErrorCode::Interrupted, "Interrupted"));
            }
            if started.elapsed() >= STALL_LIMIT {
                return Err(stalled());
            }
            state = self.shared.wait(state, POLL_INTERVAL);
        }
    }

    /// Queues `bytes` without waiting. When there is no room, the oldest
    /// replaceable items are dropped, or `bytes` itself if it is replaceable
    /// and nothing else is.
    pub fn offer(&self, bytes: Vec<u8>, replaceable: bool) -> Result<Reader> {
        let mut state = self.shared.lock();
        if let Some(result) = &state.ended {
            return reader(result);
        }
        while state.waiting > 0 && state.waiting + bytes.len() > self.limit {
            let Some(oldest) = state.queue.iter().position(|item| item.replaceable) else {
                return if replaceable {
                    Ok(Reader::Open)
                } else {
                    Err(stalled())
                };
            };
            if let Some(item) = state.queue.remove(oldest) {
                state.waiting -= item.bytes.len();
            }
        }
        self.enqueue(&mut state, bytes, replaceable);
        Ok(Reader::Open)
    }

    fn enqueue(&self, state: &mut State, bytes: Vec<u8>, replaceable: bool) {
        state.waiting += bytes.len();
        state.queue.push_back(Item { bytes, replaceable });
        self.shared.changed.notify_all();
    }

    /// Waits up to `limit` until everything queued is written.
    pub fn finish(self, limit: Duration) -> Result<Reader> {
        let started = Instant::now();
        let mut state = self.shared.lock();
        state.closed = true;
        self.shared.changed.notify_all();
        loop {
            if let Some(result) = &state.ended {
                return reader(result);
            }
            let left = limit.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Err(stalled());
            }
            state = self.shared.wait(state, left);
        }
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.changed.notify_all();
    }
}

fn write_all(shared: &Shared, writer: &mut impl Write) -> std::io::Result<()> {
    loop {
        let mut state = shared.lock();
        let item = loop {
            if let Some(item) = state.queue.pop_front() {
                break item;
            }
            if state.closed {
                return Ok(());
            }
            state = shared
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        };
        drop(state);
        writer.write_all(&item.bytes)?;
        writer.flush()?;
        shared.lock().waiting -= item.bytes.len();
        shared.changed.notify_all();
    }
}

fn reader(result: &std::io::Result<()>) -> Result<Reader> {
    match result {
        Ok(()) => Ok(Reader::Open),
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(Reader::Gone),
        Err(error) => Err(HearError::io("Cannot write to standard output", error)),
    }
}

fn stalled() -> HearError {
    HearError::new(
        ErrorCode::IoError,
        "The reader of hear's output stopped reading",
    )
    .with_hint("Read the output continuously, or close it to end hear.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, pipe};

    #[test]
    fn everything_sent_arrives_in_order() {
        let (mut reader, writer) = pipe().unwrap();
        let pump = Pump::start(writer, 1000).unwrap();
        let reading = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let cancel = CancelToken::new();
        for index in 0..2000_u32 {
            let sent = pump.send(index.to_le_bytes().repeat(100), &cancel).unwrap();
            assert_eq!(sent, Reader::Open);
        }
        assert_eq!(pump.finish(Duration::from_secs(5)).unwrap(), Reader::Open);
        let bytes = reading.join().unwrap();
        let expected: Vec<u8> = (0..2000_u32)
            .flat_map(|index| index.to_le_bytes().repeat(100))
            .collect();
        assert_eq!(bytes, expected);
    }

    #[test]
    fn a_reader_that_never_reads_holds_up_nobody() {
        let (reader, writer) = pipe().unwrap();
        let pump = Pump::start(writer, 1 << 17).unwrap();
        // A loss must stay, old levels need not.
        for _ in 0..100 {
            pump.offer(vec![1; 1 << 15], true).unwrap();
        }
        pump.offer(vec![2; 1 << 15], false).unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let started = Instant::now();
        let error = pump.send(vec![0; 1 << 17], &cancel).unwrap_err();
        assert_eq!(error.code, ErrorCode::Interrupted);
        assert!(pump.finish(Duration::from_millis(50)).is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(reader);
    }

    #[test]
    fn a_closed_reader_is_noticed() {
        let (reader, writer) = pipe().unwrap();
        drop(reader);
        let pump = Pump::start(writer, 1000).unwrap();
        pump.offer(vec![1], true).unwrap();
        assert_eq!(pump.finish(Duration::from_secs(5)).unwrap(), Reader::Gone);
    }
}
