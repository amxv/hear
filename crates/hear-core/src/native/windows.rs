//! What is particular to WASAPI loopback.

use capture::{BackendId, CapabilityError, CaptureTarget};

pub(super) const BACKEND: BackendId = BackendId::Wasapi;

/// Names `--app` accepts besides the name of a process: the program's file
/// name with and without its extension.
pub(super) fn aliases(application: &CaptureTarget) -> Vec<String> {
    let Some(program) = application
        .executable_path()
        .and_then(|path| path.rsplit(['\\', '/']).next())
    else {
        return Vec::new();
    };
    let stem = program.rsplit_once('.').map(|(stem, _)| stem);
    stem.into_iter()
        .chain([program])
        .map(str::to_owned)
        .collect()
}

/// A remedy more precise than the general one.
pub(super) fn hint(error: &CapabilityError) -> Option<&'static str> {
    match error {
        CapabilityError::BackendVersionTooOld { .. } => {
            Some("Recording one application needs Windows 11 or Windows Server 2022.")
        }
        _ => None,
    }
}
