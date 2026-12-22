//! The output devices and applications that can be captured, and how a
//! selector finds one of them.
//!
//! Listing never starts a capture. Every backend resolves its selectors here,
//! so a name that is missing or matches twice fails the same way everywhere.

use serde::Serialize;

use crate::error::{ErrorCode, HearError, Result};

/// An output device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// The value `--device` takes.
    pub id: String,
    /// The name people know the device by.
    pub name: String,
    /// Whether this is the default output right now.
    pub default: bool,
    pub backend: String,
}

/// A running application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Application {
    pub name: String,
    pub pid: u32,
    /// The system's own identifier, such as a bundle identifier or the path of
    /// the program. `--app` accepts it like the name.
    pub id: Option<String>,
    /// Whether it is playing right now.
    pub playing: bool,
    pub backend: String,
    /// Other names `--app` accepts, such as the program's file name.
    #[serde(skip)]
    pub aliases: Vec<String>,
}

impl Application {
    fn is_named(&self, wanted: &str) -> bool {
        std::iter::once(&self.name)
            .chain(&self.id)
            .chain(&self.aliases)
            .any(|name| name.to_lowercase() == wanted)
    }
}

/// Output devices, the default first.
pub fn devices() -> Result<Vec<Device>> {
    #[cfg(feature = "replay")]
    if let Some(spec) = crate::replay::spec_from_env() {
        return spec?.devices();
    }
    let mut devices = native_devices()?;
    devices.sort_by(|a, b| (b.default, &a.name).cmp(&(a.default, &b.name)));
    Ok(devices)
}

/// Applications that use the audio system, those playing now first.
pub fn applications() -> Result<Vec<Application>> {
    #[cfg(feature = "replay")]
    if let Some(spec) = crate::replay::spec_from_env() {
        return spec?.applications();
    }
    let mut applications = native_applications()?;
    applications.sort_by(|a, b| (b.playing, &a.name, a.pid).cmp(&(a.playing, &b.name, b.pid)));
    Ok(applications)
}

#[cfg(feature = "native")]
use crate::native::{applications as native_applications, devices as native_devices};

#[cfg(not(feature = "native"))]
fn native_devices() -> Result<Vec<Device>> {
    Err(crate::session::no_native_capture())
}

#[cfg(not(feature = "native"))]
fn native_applications() -> Result<Vec<Application>> {
    Err(crate::session::no_native_capture())
}

/// The device with exactly this identifier.
pub fn find_device<'a>(devices: &'a [Device], id: &str) -> Result<&'a Device> {
    devices
        .iter()
        .find(|device| device.id == id)
        .ok_or_else(|| no_device(id))
}

/// The error for a device identifier that no output has.
pub(crate) fn no_device(id: &str) -> HearError {
    HearError::new(
        ErrorCode::TargetNotFound,
        format!("No output device has the ID {id:?}"),
    )
    .with_hint("Run `hear devices` to list the outputs and their IDs.")
}

/// The only application with this name. Letter case does not matter.
pub fn find_application<'a>(
    applications: &'a [Application],
    name: &str,
) -> Result<&'a Application> {
    let wanted = name.trim().to_lowercase();
    let found: Vec<&Application> = applications
        .iter()
        .filter(|application| application.is_named(&wanted))
        .collect();
    match found[..] {
        [application] => Ok(application),
        [] => Err(HearError::new(
            ErrorCode::TargetNotFound,
            format!("No running application is named {name:?}"),
        )
        .with_hint("Start the application, or run `hear apps` to list those using audio. One that runs under another name can be chosen with --pid.")),
        _ => {
            let pids: Vec<String> = found.iter().map(|app| app.pid.to_string()).collect();
            Err(HearError::new(
                ErrorCode::AmbiguousTarget,
                format!(
                    "{} applications are named {name:?}: process {}",
                    found.len(),
                    pids.join(", ")
                ),
            )
            .with_hint("Choose one with --pid.")
            .with_candidates(found.into_iter().cloned().collect()))
        }
    }
}

/// The process ID of the only application with this name or, if none has it, of
/// the only program that runs as part of another application, such as a game that
/// its launcher started. One that uses audio goes before others of its name.
pub(crate) fn find_program(
    applications: &[Application],
    name: &str,
    programs: impl FnOnce() -> Result<Vec<(Application, bool)>>,
) -> Result<u32> {
    let missing = |result: &Result<&Application>| matches!(result, Err(error) if error.code == ErrorCode::TargetNotFound);
    let found = find_application(applications, name);
    if !missing(&found) {
        return Ok(found?.pid);
    }
    let programs = programs()?;
    let audible: Vec<Application> = programs
        .iter()
        .filter(|(_, uses_audio)| *uses_audio)
        .map(|(program, _)| program.clone())
        .collect();
    let found = find_application(&audible, name);
    if !missing(&found) {
        return Ok(found?.pid);
    }
    let all: Vec<Application> = programs.into_iter().map(|(program, _)| program).collect();
    Ok(find_application(&all, name)?.pid)
}

/// The error for a process ID that no running process has.
pub(crate) fn no_process(pid: u32) -> HearError {
    HearError::new(
        ErrorCode::TargetNotFound,
        format!("No process has the ID {pid}"),
    )
    .with_hint("Run `hear apps` to list the applications using audio.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, pid: u32, alias: &str) -> Application {
        Application {
            name: name.to_owned(),
            pid,
            id: Some(format!("org.example.{alias}")),
            playing: false,
            backend: "test".to_owned(),
            aliases: vec![alias.to_owned()],
        }
    }

    #[test]
    fn names_match_whole_and_once() {
        let apps = [app("Music Player", 1, "player"), app("Game", 2, "game.bin")];
        for name in ["music player", "PLAYER", "org.example.player"] {
            assert_eq!(find_application(&apps, name).unwrap().pid, 1, "{name}");
        }
        let missing = find_application(&apps, "Music").unwrap_err();
        assert_eq!(missing.code, ErrorCode::TargetNotFound);
        let twins = [app("Game", 2, "a"), app("Game", 3, "b")];
        let error = find_application(&twins, "game").unwrap_err();
        assert_eq!(error.code, ErrorCode::AmbiguousTarget);
        assert_eq!(error.candidates.len(), 2);
    }

    #[test]
    fn a_program_inside_another_application_has_its_own_name() {
        let listed = [app("Launcher", 1, "launcher")];
        let find = |name: &str, programs: &[(u32, bool)]| {
            let games = programs
                .iter()
                .map(|&(pid, audio)| (app("Game", pid, "game"), audio));
            find_program(&listed, name, || Ok(games.collect()))
        };
        assert_eq!(find("game", &[(2, false)]).unwrap(), 2);
        // The process of a game that uses audio, not the others.
        assert_eq!(find("game", &[(2, false), (3, true)]).unwrap(), 3);
        for twins in [[(2, true), (3, true)], [(2, false), (3, false)]] {
            let error = find("game", &twins).unwrap_err();
            assert_eq!(error.code, ErrorCode::AmbiguousTarget);
        }
        let error = find("other", &[(2, true)]).unwrap_err();
        assert_eq!(error.code, ErrorCode::TargetNotFound);
        // A listed application goes first, and then no process is looked at.
        let pid = find_program(&listed, "launcher", || panic!("asked")).unwrap();
        assert_eq!(pid, 1);
    }
}
