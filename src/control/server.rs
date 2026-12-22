//! The owner's end: answers other hear commands while the watch records.
//!
//! Every client has its own thread, so none can hold up the recording or
//! another client. Samples go to one client at a time. What a client asked for
//! is fixed when it asks, also if it has to wait for its turn.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hear_core::history::Excerpt;
use hear_core::{CancelToken, CaptureTarget, HearError, History, Result, StreamFormat};
use interprocess::local_socket::{Listener, Stream, prelude::*};

use super::endpoint::{Claim, Endpoint, is_same_user};
use super::link::Link;
use super::{ExcerptHead, Refusal, Reply, Request, decode, encode};
use crate::events::{WatchSummary, Watching};

/// Most connections at once. More are closed without an answer.
const MAX_CLIENTS: usize = 16;
/// How long a client may take to send its request, and to take each part of the
/// answer.
const CLIENT_LIMIT: Duration = Duration::from_secs(5);
/// How long samples may take in total, and how long a client waits for its turn.
const TRANSFER_LIMIT: Duration = Duration::from_secs(15);
const TURN_LIMIT: Duration = Duration::from_secs(20);
/// How long `stop` waits until the source is released.
const STOP_LIMIT: Duration = Duration::from_secs(10);
/// How long the end of the watch may wait for clients.
const LEAVE_LIMIT: Duration = Duration::from_millis(500);
/// How often the owner checks that clients can still find it.
const CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// Answers clients from `start` to `finish`.
pub struct Server {
    shared: Arc<Shared>,
    endpoint: Arc<Mutex<Option<Endpoint>>>,
}

/// Why a watch ended, besides what its source reported.
pub struct Ending {
    pub summary: WatchSummary,
    /// `hear stop` asked for it.
    pub stopped: bool,
    /// Other commands could not reach it any more.
    pub unreachable: bool,
}

struct Shared {
    history: Arc<History>,
    target: CaptureTarget,
    source: StreamFormat,
    /// Ends the recording.
    cancel: CancelToken,
    stopped: CancelToken,
    unreachable: CancelToken,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    clients: usize,
    /// Whether a client is receiving samples.
    sending: bool,
    /// Set once the source is released.
    summary: Option<WatchSummary>,
}

impl Server {
    /// Opens the endpoint for a watch of `target`. A client that asks it to
    /// stop sets `cancel`.
    pub fn start(
        claim: Claim,
        history: Arc<History>,
        (target, source): (CaptureTarget, StreamFormat),
        cancel: CancelToken,
    ) -> Result<Server> {
        let (endpoint, listener) = claim.listen()?;
        let shared = Arc::new(Shared {
            history,
            target,
            source,
            cancel,
            stopped: CancelToken::new(),
            unreachable: CancelToken::new(),
            state: Mutex::default(),
            changed: Condvar::new(),
        });
        let endpoint = Arc::new(Mutex::new(Some(endpoint)));
        let theirs = Arc::clone(&shared);
        spawn("hear-accept", move || accept(&theirs, &listener))?;
        let (theirs, checked) = (Arc::clone(&shared), Arc::clone(&endpoint));
        spawn("hear-endpoint", move || check(&theirs, &checked))?;
        Ok(Server { shared, endpoint })
    }

    /// Call this once the source is released. Another watch can start from here
    /// on, and clients that wait for this one to end are told.
    pub fn finish(self) -> Ending {
        if let Some(endpoint) = lock(&self.endpoint).take() {
            endpoint.close();
        }
        let summary = self.shared.summary();
        let started = Instant::now();
        let mut state = self.shared.lock();
        state.summary = Some(summary.clone());
        self.shared.changed.notify_all();
        while state.clients > 0 && started.elapsed() < LEAVE_LIMIT {
            state = self
                .shared
                .wait(state, LEAVE_LIMIT.saturating_sub(started.elapsed()));
        }
        Ending {
            summary,
            stopped: self.shared.stopped.is_cancelled(),
            unreachable: self.shared.unreachable.is_cancelled(),
        }
    }
}

impl Shared {
    fn summary(&self) -> WatchSummary {
        let fill = self.history.fill();
        WatchSummary {
            pid: std::process::id(),
            target: self.target.clone(),
            source: self.source,
            buffer_seconds: self.history.seconds(),
            seconds: fill.end_seconds,
            losses: fill.losses,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, limit: Duration) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, limit)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// Waits until `take` gets what it wants from the state.
    fn wait_for<T>(
        &self,
        limit: Duration,
        mut take: impl FnMut(&mut State) -> Option<T>,
    ) -> Option<T> {
        let started = Instant::now();
        let mut state = self.lock();
        loop {
            if let Some(found) = take(&mut state) {
                return Some(found);
            }
            let left = limit.saturating_sub(started.elapsed());
            if left.is_zero() {
                return None;
            }
            state = self.wait(state, left);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A counted connection.
struct Guest(Arc<Shared>);

impl Guest {
    fn admit(shared: &Arc<Shared>) -> Option<Guest> {
        let mut state = shared.lock();
        if state.clients >= MAX_CLIENTS {
            return None;
        }
        state.clients += 1;
        Some(Guest(Arc::clone(shared)))
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        self.0.lock().clients -= 1;
        self.0.changed.notify_all();
    }
}

/// The right to send samples.
struct Turn<'a>(&'a Shared);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.lock().sending = false;
        self.0.changed.notify_all();
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> Result<()> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .map(|_| ())
        .map_err(|error| HearError::io("Cannot start a thread", &error))
}

/// Ends with the process: nothing else can end the wait for a client.
fn accept(shared: &Arc<Shared>, listener: &Listener) {
    loop {
        match listener.accept() {
            Ok(stream) => {
                if let Some(guest) = Guest::admit(shared) {
                    let _ = spawn("hear-client", move || attend(stream, guest));
                }
            }
            // Too many open files, for example. Clients that wait are not lost.
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Ends the watch if its files are removed. Nobody could stop it otherwise, and
/// a second one could start.
fn check(shared: &Shared, endpoint: &Mutex<Option<Endpoint>>) {
    loop {
        let ended = shared.wait_for(CHECK_INTERVAL, |state| {
            state.summary.is_some().then_some(())
        });
        match lock(endpoint).as_ref() {
            Some(endpoint) if ended.is_none() => {
                if !endpoint.is_reachable() {
                    shared.unreachable.cancel();
                    shared.cancel.cancel();
                    return;
                }
            }
            _ => return,
        }
    }
}

fn attend(stream: Stream, guest: Guest) {
    if !is_same_user(&stream) {
        return;
    }
    let shared = Arc::clone(&guest.0);
    let Ok(mut link) = Link::new(stream, guest) else {
        return;
    };
    let Ok(line) = link.receive_line(CLIENT_LIMIT, &CancelToken::new()) else {
        return;
    };
    let answered = match decode(&line) {
        Err(error) => reply(&link, Reply::Refused(Refusal::from(&error))),
        Ok(Request::Status) => {
            let status = Watching {
                available_seconds: shared.history.fill().available_seconds,
                summary: shared.summary(),
            };
            reply(&link, Reply::Status(status))
        }
        Ok(Request::Last { frames }) => match shared.history.last(frames) {
            Err(error) => reply(&link, Reply::Refused(Refusal::from(&error))),
            Ok(excerpt) => send(&shared, &link, excerpt),
        },
        Ok(Request::Stop) => {
            shared.stopped.cancel();
            shared.cancel.cancel();
            shared
                .wait_for(STOP_LIMIT, |state| state.summary.clone())
                .is_some_and(|summary| reply(&link, Reply::Stopped(summary)))
        }
    };
    if answered {
        link.finish(CLIENT_LIMIT);
    }
}

fn reply(link: &Link, reply: Reply) -> bool {
    encode(reply).is_ok_and(|line| link.send(line))
}

/// Sends an excerpt. False if the client did not take all of it.
fn send(shared: &Shared, link: &Link, excerpt: Excerpt) -> bool {
    let head = ExcerptHead {
        target: shared.target.clone(),
        source: shared.source,
        start_frame: excerpt.start_frame,
        frames: excerpt.frames,
    };
    if !reply(link, Reply::Excerpt(head)) {
        return false;
    }
    let turn = shared.wait_for(TURN_LIMIT, |state| {
        (!std::mem::replace(&mut state.sending, true)).then_some(())
    });
    if turn.is_none() {
        return false;
    }
    let _turn = Turn(shared);
    let started = Instant::now();
    for piece in excerpt {
        let bytes = piece.iter().flat_map(|sample| sample.to_le_bytes());
        if started.elapsed() > TRANSFER_LIMIT || !link.send(bytes.collect()) {
            return false;
        }
    }
    true
}
