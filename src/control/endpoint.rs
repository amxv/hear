//! Where the endpoint is, who owns it and who may use it.
//!
//! The owner holds a lock on a file in a directory that belongs to the user
//! alone. The system releases the lock when the owner ends, however it ends. So
//! whoever gets the lock knows that anything an earlier owner left there is
//! stale, and a live owner cannot be displaced.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hear_core::{ErrorCode, HearError, Result};
use interprocess::local_socket::{Listener, Stream};

#[cfg(unix)]
#[path = "endpoint_unix.rs"]
mod system;
#[cfg(windows)]
#[path = "endpoint_windows.rs"]
mod system;

pub(super) use system::hang_up;

const LOCK: &str = "watch.lock";
/// How long to try for a lock that a client may be testing.
const CLAIM_LIMIT: Duration = Duration::from_millis(250);
/// How long an owner may take from its lock to its endpoint, or to accept.
const CONNECT_LIMIT: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_millis(20);

/// The right to be this user's only watch, held until it is dropped.
pub struct Claim {
    dir: PathBuf,
    lock: File,
}

/// Takes the right to own the endpoint, or fails with `already_watching`.
pub fn claim() -> Result<Claim> {
    let dir = system::directory()?;
    system::make_private(&dir)?;
    let path = dir.join(LOCK);
    let failed = |error: &std::io::Error| {
        HearError::io(format_args!("Cannot lock {}", path.display()), error)
    };
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    let lock = options.open(&path).map_err(|error| failed(&error))?;
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(Claim { dir, lock }),
            Err(TryLockError::Error(error)) => return Err(failed(&error)),
            Err(TryLockError::WouldBlock) if started.elapsed() < CLAIM_LIMIT => {
                std::thread::sleep(RETRY);
            }
            Err(TryLockError::WouldBlock) => {
                return Err(HearError::new(
                    ErrorCode::AlreadyWatching,
                    "A watch is already running",
                )
                .with_hint("Use it with `hear last`, or end it with `hear stop`."));
            }
        }
    }
}

impl Claim {
    /// Opens the endpoint in place of whatever an earlier owner left.
    pub(super) fn listen(self) -> Result<(Endpoint, Listener)> {
        let (listener, address) = system::listen(&self.dir)
            .map_err(|error| HearError::io("Cannot open the watch to other commands", &error))?;
        let endpoint = Endpoint {
            claim: self,
            address,
        };
        Ok((endpoint, listener))
    }
}

/// The endpoint while its owner lives.
pub(super) struct Endpoint {
    claim: Claim,
    address: system::Address,
}

impl Endpoint {
    /// Whether clients still find this owner. False once its files are gone or
    /// belong to someone else.
    pub(super) fn is_reachable(&self) -> bool {
        system::is_same_file(&self.claim.dir.join(LOCK), &self.claim.lock)
            && self.address.is_present()
    }

    /// Gives up the address and the lock, so that another watch can start.
    pub(super) fn close(self) {
        if self.is_reachable() {
            self.address.remove();
        }
    }
}

/// Connects to this user's watch. `None` when there is none.
pub(super) fn connect() -> Result<Option<Stream>> {
    let dir = system::directory()?;
    if !system::is_private(&dir)? {
        return Ok(None);
    }
    let failed = |error: std::io::Error| HearError::io("Cannot reach the watch", &error);
    let lock = match File::open(dir.join(LOCK)) {
        Ok(lock) => lock,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    // An unanswered connection attempt can block, so it gets its own thread.
    let (sender, attempts) = mpsc::sync_channel(0);
    std::thread::Builder::new()
        .name("hear-connect".to_owned())
        .spawn(move || {
            loop {
                let attempt = system::connect(&dir);
                let connected = attempt.is_ok();
                if sender.send(attempt).is_err() || connected {
                    break;
                }
                std::thread::sleep(RETRY);
            }
        })
        .map_err(failed)?;
    let started = Instant::now();
    loop {
        // A free lock means that nobody is there, whatever files say.
        match lock.try_lock_shared() {
            Ok(()) => return Ok(None),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(failed(error)),
        }
        let left = CONNECT_LIMIT.saturating_sub(started.elapsed());
        match attempts.recv_timeout(left) {
            Ok(Ok(stream)) if system::is_same_user(&stream) => return Ok(Some(stream)),
            Ok(Ok(_)) => {
                return Err(HearError::new(
                    ErrorCode::AccessDenied,
                    "The watch belongs to another user",
                )
                .with_hint("Only the user who started a watch can use it."));
            }
            // The owner has its lock but not its endpoint yet, or is ending.
            Ok(Err(error))
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused | ErrorKind::WouldBlock
                ) && !left.is_zero() => {}
            Ok(Err(error)) if error.kind() == ErrorKind::PermissionDenied => {
                return Err(failed(error));
            }
            _ => {
                return Err(HearError::new(
                    ErrorCode::NotWatching,
                    "A watch is starting, but it is not ready",
                )
                .with_hint("Try again once `hear watch` says that it is listening."));
            }
        }
    }
}

/// Whether a connection comes from the user this process runs as.
pub(super) fn is_same_user(stream: &Stream) -> bool {
    system::is_same_user(stream)
}
