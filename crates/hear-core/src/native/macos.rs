//! What is particular to Core Audio process taps.
//!
//! macOS does not report a refused permission. A tap without it opens, runs and
//! delivers zeros, exactly like a source that plays silence, so [`permit`] asks
//! before a session opens. A tap also goes on with zeros when its output
//! disappears or its application moves to another output, so the reader confirms
//! digital silence through [`idle_check`] before it passes it on.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use capture::{
    BackendId, CapabilityError, CaptureManager, CaptureTarget, Discovery, DiscoveryFilter,
    PermissionKind, PermissionState,
};

use super::idle::{Alive, Check, LONGEST_INTERVAL};
use super::reader::broken;
use super::{OPEN_LIMIT, audio_error, backends, discovery, request};
use crate::error::{ErrorCode, HearError, Result};
use crate::live::STALL_DEADLINE;
use crate::target::TargetKind;

pub(super) const BACKEND: BackendId = BackendId::CoreAudio;

/// How often a waiting check looks whether it is still needed.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// How often the system is asked whether an application plays. That reads every
/// running process, so it is not done with each check.
const SCAN_INTERVAL: Duration = Duration::from_secs(1);
/// An output may start this late after an application begins to play, for
/// example while wireless headphones wake up. Shorter sounds on another output
/// go unnoticed.
const START_LIMIT: Duration = Duration::from_secs(2);
/// How long an application plays before a new tap may be opened, so that it does
/// not hold up one that is about to play.
const SETTLE_TIME: Duration = Duration::from_secs(1);
/// An application stays on an output for about two seconds after it stopped or
/// moved to another, and a new tap still starts there.
const LINGER_TIME: Duration = Duration::from_secs(3);
/// A new tap of an application that plays starts well within this time.
const PROBE_LIMIT: Duration = Duration::from_secs(1);
/// Silence that waits longer than this for a check would look like a source that
/// stopped. Half a second is left for the check itself.
const _: () = {
    let after_sound = LINGER_TIME.as_millis();
    let later = LONGEST_INTERVAL.as_millis() + SETTLE_TIME.as_millis();
    let start = if after_sound > later {
        after_sound
    } else {
        later
    };
    assert!(start + PROBE_LIMIT.as_millis() + 500 < STALL_DEADLINE.as_millis());
};
/// How long a new tap vouches for the zeros of an application that plays on.
const TRUST: Duration = Duration::from_secs(30);

const ALLOW: &str = "Open System Settings, Privacy & Security, Screen & System Audio Recording. Under System Audio Recording Only, add or turn on the app that runs hear, such as your terminal. Then retry.";

/// Makes sure that macOS lets hear record system audio, which shows its prompt
/// if nobody has decided yet.
///
/// The library's probe creates a private tap, never starts it and changes its
/// description, which macOS allows only with the system audio permission. The
/// permission to record the screen also covers audio, but not that change. A tap
/// then misses every process that begins to play later, so it is enough for an
/// output and not for an application.
pub(super) fn permit(kind: TargetKind) -> Result<()> {
    let report = capture::request_permission_kinds(
        &[PermissionKind::SystemAudio],
        &backends()?,
        OPEN_LIMIT,
        false,
    )
    .map_err(audio_error)?;
    let screen = report.screen_recording().is_granted();
    match report.system_audio().state {
        PermissionState::Granted => Ok(()),
        _ if screen && kind != TargetKind::Application => Ok(()),
        // The library asks nothing in a remote session.
        PermissionState::Unknown => Err(denied(
            "macOS cannot confirm here that hear may record system audio",
        )
        .with_hint("Run hear in a terminal on this Mac's desktop instead of over SSH.")),
        _ if screen => Err(denied(
            "macOS lets hear record whole outputs, but not one application alone",
        )),
        _ => Err(denied("macOS does not allow hear to record system audio")),
    }
}

fn denied(message: &str) -> HearError {
    HearError::new(ErrorCode::AccessDenied, message).with_hint(ALLOW)
}

/// Extends `alive` for an application: while it plays, its sound must also go to
/// the output that is tapped.
///
/// A tap that never starts for an application that plays is on the wrong output.
/// One that has started delivers zeros even after the application moved to
/// another output, just as it does for one that plays silence. A new tap tells
/// those apart, because it starts only for an application on its output. The
/// library taps the default output of the moment, so that must be the same.
///
/// A new tap also holds up an application that is about to play. It is therefore
/// opened only for one that has been playing for a while, and rarely.
pub(super) fn idle_check(alive: Alive, target: &CaptureTarget, now: &Discovery) -> Result<Check> {
    let Some(pid) = target.pid() else {
        return Ok(Arc::new(move |_| alive()));
    };
    let target = target.clone();
    let tapped = now.default_output_device_id().map_err(audio_error)?;
    let memory = Mutex::new(Memory::default());
    Ok(Arc::new(move |doubt| {
        alive()?;
        let mut memory = memory.lock().unwrap_or_else(PoisonError::into_inner);
        let recent = |at: Instant, age| at > doubt.last_sound && at.elapsed() < age;
        if memory.quiet.is_some_and(|at| recent(at, SCAN_INTERVAL)) {
            return Ok(());
        }
        if !playing(pid)? {
            *memory = Memory::quiet_now();
            return Ok(());
        }
        memory.quiet = None;
        let output = discovery()?.default_output_device_id();
        let same = output.map_err(audio_error)? == tapped;
        if doubt.zeros && same && memory.proved.is_some_and(|at| recent(at, TRUST)) {
            return Ok(());
        }
        let started = Instant::now();
        let mut scanned = started;
        let ready = || {
            if doubt.zeros {
                started.elapsed() >= SETTLE_TIME && doubt.last_sound.elapsed() >= LINGER_TIME
            } else {
                started.elapsed() >= START_LIMIT
            }
        };
        while !ready() {
            std::thread::sleep(POLL_INTERVAL);
            if doubt.is_settled() {
                return Ok(());
            }
            if scanned.elapsed() >= SCAN_INTERVAL / 4 {
                if !playing(pid)? {
                    *memory = Memory::quiet_now();
                    return Ok(());
                }
                scanned = Instant::now();
            }
        }
        if !doubt.zeros || !same {
            return Err(elsewhere());
        }
        let mut tap = CaptureManager::open(request(target.clone())?).map_err(audio_error)?;
        tap.arm();
        let arrived = tap.read(1, PROBE_LIMIT).is_ok_and(|read| read.frames > 0);
        drop(tap);
        if !arrived && playing(pid)? {
            return Err(elsewhere());
        }
        memory.proved = Some(Instant::now());
        Ok(())
    }))
}

/// What the checks of one session found so far.
#[derive(Default)]
struct Memory {
    /// When the application was last seen not to play.
    quiet: Option<Instant>,
    /// When a new tap showed that it plays on the tapped output.
    proved: Option<Instant>,
}

impl Memory {
    fn quiet_now() -> Self {
        Memory {
            quiet: Some(Instant::now()),
            proved: None,
        }
    }
}

/// Whether a process or the application it is the main process of plays now.
fn playing(pid: u32) -> Result<bool> {
    let stopped = |_| broken("the audio service stopped");
    let discovery = discovery()?;
    let playing = DiscoveryFilter {
        include_applications: true,
        ..DiscoveryFilter::processes(true, false)
    };
    let found = discovery.discover(playing).map_err(stopped)?;
    Ok(found.targets.iter().any(|target| target.pid() == Some(pid)))
}

fn elsewhere() -> HearError {
    HearError::new(
        ErrorCode::Unsupported,
        "The application is playing on an output other than the one recorded",
    )
    .with_hint("macOS records an application on the default output only. Make its output the default and retry, or record that output with --device.")
}

/// Whether a source runs all the time, also when nobody plays.
pub(super) fn is_continuous(kind: TargetKind) -> bool {
    kind != TargetKind::Application
}

/// Runs this thread like an audio thread. The library's queue holds 40 ms, and a
/// normal thread on a busy Mac now and then waits longer than that.
///
/// Without this priority hear still works and reports any loss.
pub(super) fn prioritize(sample_rate: u32) {
    let _ =
        audio_thread_priority::promote_current_thread_to_real_time(sample_rate / 100, sample_rate);
}

/// Names `--app` accepts besides the name and bundle identifier of a process:
/// the program's file name and the name of its outermost application bundle.
pub(super) fn aliases(application: &CaptureTarget) -> Vec<String> {
    let Some(path) = application.executable_path() else {
        return Vec::new();
    };
    let bundle = path
        .split('/')
        .find_map(|component| component.strip_suffix(".app"));
    let program = path.rsplit('/').next();
    bundle
        .into_iter()
        .chain(program)
        .map(str::to_owned)
        .collect()
}

/// A remedy more precise than the general one.
pub(super) fn hint(error: &CapabilityError) -> Option<&'static str> {
    match error {
        CapabilityError::PermissionDenied => Some(ALLOW),
        CapabilityError::BackendVersionTooOld { .. } => Some("hear needs macOS 14.2 or later."),
        _ => None,
    }
}
