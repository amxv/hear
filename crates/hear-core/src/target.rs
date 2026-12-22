//! What a capture session listens to.

use serde::{Deserialize, Serialize};

/// How the caller asked for a source. Resolved into a [`CaptureTarget`]
/// when a session opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetSelector {
    /// The default output device at arm time.
    DefaultOutput,
    /// A named output device by stable identifier.
    Device(String),
    /// The only application with this name, see [`crate::catalog`].
    Application(String),
    /// A process, with its children, by process ID.
    Pid(u32),
}

/// The kind of source a session resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TargetKind {
    DefaultOutput,
    Device,
    Application,
}

/// Which sound the resolved source actually contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TargetScope {
    /// Everything mixed to an output device.
    DeviceMix,
    /// One process.
    Process,
    /// A process and its children.
    ProcessTree,
}

/// One resolved source with a declared scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureTarget {
    pub kind: TargetKind,
    pub scope: TargetScope,
    /// Human-readable name of the device or application.
    pub name: String,
    /// Backend identifier usable with `--device`, when one exists.
    pub id: Option<String>,
    /// Process ID for application targets.
    pub pid: Option<u32>,
    /// Audio backend that serves the target, for example `pipewire`.
    pub backend: String,
}
