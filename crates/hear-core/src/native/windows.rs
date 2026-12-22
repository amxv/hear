//! What is particular to WASAPI loopback.
//!
//! When the Windows Audio service stops or restarts, an open stream delivers
//! silence from then on, and Windows still lists processes. So hear watches the
//! service itself.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use capture::{BackendId, CapabilityError, CaptureTarget};
use thread_priority::{ThreadPriority, set_current_thread_priority};
use windows_service::service::{ServiceAccess, ServiceState};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

use super::idle::Alive;
use super::reader::broken;
use crate::error::{ErrorCode, HearError, Result};
use crate::target::TargetKind;

pub(super) const BACKEND: BackendId = BackendId::Wasapi;

/// The first build of Windows that can record one application.
const PROCESS_LOOPBACK_BUILD: u32 = 20348;
/// How often the audio service is asked for its state.
const SERVICE_INTERVAL: Duration = Duration::from_millis(500);

/// Names `--app` accepts besides the name of a process: the program's file
/// name with and without its extension.
pub(super) fn aliases(application: &CaptureTarget) -> Vec<String> {
    application
        .executable_path()
        .map(|path| program_names(path))
        .unwrap_or_default()
}

fn program_names(path: &str) -> Vec<String> {
    let program = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let stem = program.rsplit_once('.').map(|(stem, _)| stem);
    stem.into_iter()
        .chain([program])
        .map(str::to_owned)
        .collect()
}

/// The process that runs the audio service. Fails while it is stopped.
fn audio_service() -> Result<u32> {
    let query = || {
        ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?
            .open_service("audiosrv", ServiceAccess::QUERY_STATUS)?
            .query_status()
    };
    let status = query().map_err(|error| {
        broken(format_args!(
            "cannot ask for the state of the Windows Audio service: {error}"
        ))
    })?;
    status
        .process_id
        .filter(|_| status.current_state == ServiceState::Running)
        .ok_or_else(|| {
            HearError::new(
                ErrorCode::Unsupported,
                "The Windows Audio service is stopped",
            )
            .with_hint("Start the Windows Audio service and retry.")
        })
}

pub(super) fn require_service() -> Result<()> {
    audio_service().map(drop)
}

/// Notices that the audio service stopped or restarted while a stream is open.
pub(super) struct ServiceWatch {
    process: u32,
    lost: Receiver<HearError>,
    /// The watching thread ends when this is dropped.
    _open: Sender<()>,
}

impl ServiceWatch {
    pub(super) fn start() -> Result<Self> {
        let process = audio_service()?;
        let (open, closed) = channel();
        let (sender, lost) = channel();
        std::thread::Builder::new()
            .name("hear-service".to_owned())
            .spawn(move || {
                while closed.recv_timeout(SERVICE_INTERVAL) == Err(RecvTimeoutError::Timeout) {
                    if let Err(error) = still_runs_as(process) {
                        let _ = sender.send(error);
                        break;
                    }
                }
            })
            .map_err(|error| HearError::io("Cannot watch the audio service", &error))?;
        Ok(ServiceWatch {
            process,
            lost,
            _open: open,
        })
    }

    pub(super) fn lost(&self) -> Option<HearError> {
        self.lost.try_recv().ok()
    }

    /// Lets `alive` ask for the service first.
    pub(super) fn extend(&self, alive: Alive) -> Alive {
        let process = self.process;
        Arc::new(move || still_runs_as(process).and_then(|()| alive()))
    }
}

fn still_runs_as(process: u32) -> Result<()> {
    match audio_service() {
        Ok(now) if now == process => Ok(()),
        _ => Err(broken("the Windows Audio service stopped")),
    }
}

/// Whether a source runs all the time. On Windows an output also delivers nothing
/// while nobody plays.
pub(super) fn is_continuous(_kind: TargetKind) -> bool {
    false
}

/// Runs this thread before ordinary ones. The library queues only 40 ms,
/// and at normal priority Windows let the thread wait longer than that now and
/// then, even on a quiet machine. Without the right to do so, hear goes on.
pub(super) fn prioritize(_sample_rate: u32) {
    let _ = set_current_thread_priority(ThreadPriority::Max);
}

/// A remedy more precise than the general one.
pub(super) fn hint(error: &CapabilityError) -> Option<&'static str> {
    match error {
        CapabilityError::BackendVersionTooOld { required, .. } => {
            Some(if required.2 == PROCESS_LOOPBACK_BUILD {
                "Recording one application needs Windows 11 or Windows Server 2022. Record a whole output instead."
            } else {
                "hear needs Windows 10 version 2004 or later."
            })
        }
        // Windows asks for no permission to record what it plays. It refuses
        // access to processes of other users and of administrators.
        CapabilityError::PermissionDenied => Some(
            "Run hear as the user who runs the application, or as administrator if the application does.",
        ),
        CapabilityError::DeviceUnavailable => Some(
            "Check that the output is connected, that no program uses it exclusively and that the Windows Audio service is running.",
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};

    use super::super::*;
    use super::{ServiceWatch, program_names};

    #[test]
    fn a_program_goes_by_its_file_name() {
        assert_eq!(
            program_names(r"C:\Program Files\Müsik 1.2\Müsik.App.exe"),
            ["Müsik.App", "Müsik.App.exe"]
        );
        assert_eq!(program_names("System"), ["System"]);
    }

    #[test]
    fn a_failed_open_names_its_remedy() {
        let old = |build| CapabilityError::BackendVersionTooOld {
            backend: BackendId::Wasapi,
            required: (10, 0, build),
            observed: (10, 0, 19045),
        };
        for (error, kind, code, hint) in [
            // Never answered with a recording of the whole output.
            (
                old(20348),
                TargetKind::Application,
                ErrorCode::Unsupported,
                "Windows 11",
            ),
            (
                old(19041),
                TargetKind::Device,
                ErrorCode::Unsupported,
                "Windows 10",
            ),
            (
                CapabilityError::PidReused,
                TargetKind::Application,
                ErrorCode::TargetLost,
                "disappeared",
            ),
            (
                CapabilityError::PermissionDenied,
                TargetKind::Application,
                ErrorCode::AccessDenied,
                "administrator",
            ),
        ] {
            let error = open_error(&error, kind);
            assert_eq!(error.code, code, "{error}");
            assert!(error.hint.as_deref().unwrap().contains(hint), "{error:?}");
        }
    }

    /// A process that lives until it is dropped.
    struct Sleeper(Child);

    impl Sleeper {
        fn start() -> Self {
            Sleeper(
                Command::new("ping")
                    .args(["-n", "60", "127.0.0.1"])
                    .stdout(Stdio::null())
                    .spawn()
                    .unwrap(),
            )
        }
    }

    impl Drop for Sleeper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn resolve(pid: u32) -> Result<(capture::CaptureTarget, CaptureTarget)> {
        let discovery = discovery()?;
        process(&discovery, running(&discovery)?, pid)
    }

    #[test]
    fn a_process_is_pinned_by_its_start_time() {
        let (mut first, second) = (Sleeper::start(), Sleeper::start());
        let (native, target) = resolve(first.0.id()).unwrap();
        assert_eq!(target.scope, TargetScope::ProcessTree);
        assert_eq!(native.scope(), ProcessScope::Tree);
        assert!(target.name.eq_ignore_ascii_case("ping.exe"), "{target:?}");
        ServiceWatch::start()
            .unwrap()
            .extend(alive(&native, &target))()
        .unwrap();

        // The ID now belongs to a process that started at another time.
        let reused = CaptureTarget {
            pid: Some(second.0.id()),
            ..target.clone()
        };
        let error = alive(&native, &reused)().unwrap_err();
        assert_eq!(error.code, ErrorCode::TargetLost);

        first.0.kill().unwrap();
        first.0.wait().unwrap();
        let error = alive(&native, &target)().unwrap_err();
        assert_eq!(error.code, ErrorCode::TargetLost);
        // Still held open by this test, so its ID is not free yet.
        let error = resolve(first.0.id()).unwrap_err();
        assert_eq!(error.code, ErrorCode::TargetNotFound);
    }
}
