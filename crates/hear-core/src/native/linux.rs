//! What is particular to PipeWire.

use capture::{BackendId, CapabilityError, CaptureTarget};

pub(super) const BACKEND: BackendId = BackendId::PipeWire;

/// Names `--app` accepts besides the name and identifier of a process. The
/// kernel cuts process names at 15 characters, so the file name matters.
pub(super) fn aliases(application: &CaptureTarget) -> Vec<String> {
    application
        .executable_path()
        .and_then(|path| path.rsplit('/').next())
        .map(str::to_owned)
        .into_iter()
        .collect()
}

/// A remedy more precise than the general one.
pub(super) fn hint(error: &CapabilityError) -> Option<&'static str> {
    match error {
        CapabilityError::ClientLibraryUnavailable { .. } => Some(
            "Install PipeWire 0.3.65 or later. hear needs its client library, libpipewire-0.3.",
        ),
        CapabilityError::ServerUnavailable => {
            Some("Run hear in a desktop session where PipeWire is running.")
        }
        _ => None,
    }
}
