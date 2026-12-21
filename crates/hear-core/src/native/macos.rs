//! What is particular to Core Audio process taps.

use capture::{BackendId, CapabilityError, CaptureTarget};

pub(super) const BACKEND: BackendId = BackendId::CoreAudio;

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
        CapabilityError::PermissionDenied => Some(
            "Open System Settings, Privacy & Security, Screen & System Audio Recording, and allow the app that runs hear.",
        ),
        CapabilityError::BackendVersionTooOld { .. } => Some("hear needs macOS 14.2 or later."),
        _ => None,
    }
}
