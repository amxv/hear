//! A connection whose other end can never block hear.
//!
//! Named pipes have no time limits of their own, so on every system one thread
//! reads and another writes, and only they can be held up by the other end.

use std::io::{self, ErrorKind, Read, Write};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use hear_core::pump::{Pump, Reader};
use hear_core::{CancelToken, HearError, Result};
use interprocess::local_socket::Stream;

use super::endpoint::hang_up;

/// Bytes per read, and reads that may wait to be taken.
const CHUNK_BYTES: usize = 64 * 1024;
const CHUNKS: usize = 4;
/// Bytes that may wait to be sent.
const QUEUE_BYTES: usize = 256 * 1024;
/// Longest message besides samples.
const MAX_LINE_BYTES: usize = 64 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Why nothing more can be received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Silence {
    /// The other end is gone.
    Closed,
    TimedOut,
    Cancelled,
}

pub struct Link {
    pump: Pump,
    incoming: Receiver<Vec<u8>>,
    /// Received after the last line that was taken.
    rest: Vec<u8>,
    end: HangUp,
}

/// Hangs up when it is dropped, which also ends the threads where the system
/// allows it.
struct HangUp(Arc<Stream>);

impl Drop for HangUp {
    fn drop(&mut self) {
        hang_up(&self.0);
    }
}

impl Link {
    /// `keep` is dropped once no thread waits on the connection any more.
    pub fn new(stream: Stream, keep: impl Send + 'static) -> Result<Link> {
        let stream = Arc::new(stream);
        let (sender, incoming) = mpsc::sync_channel(CHUNKS);
        let reader = Arc::clone(&stream);
        std::thread::Builder::new()
            .name("hear-link".to_owned())
            .spawn(move || {
                let _keep = keep;
                let mut buffer = vec![0; CHUNK_BYTES];
                loop {
                    match (&*reader).read(&mut buffer) {
                        Err(error) if error.kind() == ErrorKind::Interrupted => {}
                        Ok(count) if count > 0 => {
                            if sender.send(buffer[..count].to_vec()).is_err() {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
            })
            .map_err(|error| HearError::io("Cannot start a connection thread", &error))?;
        Ok(Link {
            pump: Pump::start(Writer(Arc::clone(&stream)), QUEUE_BYTES)?,
            incoming,
            rest: Vec::new(),
            end: HangUp(stream),
        })
    }

    /// Queues bytes. False once the other end is gone or takes nothing for 5 s.
    pub fn send(&self, bytes: Vec<u8>) -> bool {
        matches!(self.pump.send(bytes, &CancelToken::new()), Ok(Reader::Open))
    }

    /// The next bytes.
    pub fn receive(
        &mut self,
        limit: Duration,
        cancel: &CancelToken,
    ) -> std::result::Result<Vec<u8>, Silence> {
        if !self.rest.is_empty() {
            return Ok(std::mem::take(&mut self.rest));
        }
        let started = Instant::now();
        loop {
            if cancel.is_cancelled() {
                return Err(Silence::Cancelled);
            }
            let left = limit.saturating_sub(started.elapsed());
            match self.incoming.recv_timeout(left.min(POLL_INTERVAL)) {
                Ok(bytes) => return Ok(bytes),
                Err(RecvTimeoutError::Disconnected) => return Err(Silence::Closed),
                Err(RecvTimeoutError::Timeout) if left.is_zero() => return Err(Silence::TimedOut),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// The next line. A longer one than any message counts as closed.
    pub fn receive_line(
        &mut self,
        limit: Duration,
        cancel: &CancelToken,
    ) -> std::result::Result<Vec<u8>, Silence> {
        let started = Instant::now();
        let mut line = Vec::new();
        while line.len() <= MAX_LINE_BYTES {
            let left = limit.saturating_sub(started.elapsed());
            let bytes = self.receive(left, cancel)?;
            let Some(end) = bytes.iter().position(|&byte| byte == b'\n') else {
                line.extend_from_slice(&bytes);
                continue;
            };
            line.extend_from_slice(&bytes[..end]);
            self.rest = bytes[end + 1..].to_vec();
            return Ok(line);
        }
        Err(Silence::Closed)
    }

    /// Delivers what is queued, then waits until the other end has it all and
    /// hangs up, for up to `limit` each.
    pub fn finish(self, limit: Duration) {
        let Link {
            pump,
            incoming,
            end,
            ..
        } = self;
        if matches!(pump.finish(limit), Ok(Reader::Open)) {
            let started = Instant::now();
            while incoming
                .recv_timeout(limit.saturating_sub(started.elapsed()))
                .is_ok()
            {}
        }
        drop(end);
    }
}

struct Writer(Arc<Stream>);

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (&*self.0).write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
