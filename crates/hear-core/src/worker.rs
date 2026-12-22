//! Work that may never return, such as a call into a service that hangs.

use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};

/// How often a waiting caller looks at its cancellation token.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The answer of work on a thread of its own. Dropping it abandons the work: the
/// thread goes on until the work returns or the process ends.
pub(crate) struct Pending<T>(Receiver<T>);

pub(crate) fn start<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<Pending<T>> {
    let (sender, answer) = sync_channel(1);
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let _ = sender.send(work());
        })
        .map_err(|error| HearError::io("Cannot start a thread", &error))?;
    Ok(Pending(answer))
}

impl<T> Pending<T> {
    /// The answer, or `None` if there is none by `end`. An answer that is already
    /// there counts even when it is late or the caller was cancelled.
    pub(crate) fn wait(&self, end: Instant, cancel: &CancelToken) -> Result<Option<T>> {
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.0.recv_timeout(left.min(POLL_INTERVAL)) {
                Ok(answer) => return Ok(Some(answer)),
                Err(_) if cancel.is_cancelled() => {
                    return Err(HearError::new(ErrorCode::Interrupted, "Interrupted"));
                }
                Err(RecvTimeoutError::Timeout) if Instant::now() < end => {}
                Err(_) => return Ok(None),
            }
        }
    }
}
