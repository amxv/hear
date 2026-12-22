//! What is particular to PipeWire.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use capture::{BackendId, CapabilityError, CaptureTarget, ReadResult};

use super::reader::{Alive, Check, Gap};
use super::timeline::Timeline;
use super::{LIST_LIMIT, within};
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};

pub(super) const BACKEND: BackendId = BackendId::PipeWire;

/// How PipeWire treats the streams hear opens. The capture library has no
/// options for these, but PipeWire applies them from the environment.
///
/// - `node.latency`: the library asks for 256 frames. That changes the block
///   size of the whole output, and everyone listening hears a click. Without a
///   request the output keeps the size it has.
/// - `node.dont-fallback`: a chosen output that disappears before the stream is
///   linked is an error. WirePlumber 0.5 would link the default output instead.
/// - `node.dont-move`: when a mixer moves the stream, WirePlumber 0.5 would add
///   the other source to the recording.
/// - `channelmix.lock-volumes`: a volume or mute once set on hear in a mixer
///   would be remembered and make every later recording quiet.
const STREAM_SETTINGS: &str = "{ node.latency = null, node.dont-fallback = true, \
     node.dont-move = true, channelmix.lock-volumes = true }";
const SETTINGS: &str = "PIPEWIRE_PROPS";
/// PipeWire's client library logs to stderr, where scripts expect one JSON error
/// and nothing else. Whoever sets this variable wants the log.
const LOG_LEVEL: &str = "PIPEWIRE_DEBUG";
/// Without a default output in PipeWire the library asks PulseAudio for one, even
/// when a request forbids that backend. This names a client library that does not
/// exist, so it cannot.
const PULSEAUDIO: (&str, &str) = ("CSPA_PULSE_SO", "not-used-by-hear");
/// Variables that would overrule the settings or send a stream elsewhere.
const OVERRIDES: [&str; 5] = [
    "PIPEWIRE_NODE",
    "PIPEWIRE_AUTOCONNECT",
    "PIPEWIRE_LATENCY",
    "PIPEWIRE_QUANTUM",
    "PIPEWIRE_RATE",
];
/// How often the processes of a recorded application are looked at.
const FAMILY_INTERVAL: Duration = Duration::from_millis(500);

/// Replaces this process with itself, once, with the settings above. A running
/// program cannot change its own environment without unsafe code.
///
/// A failure is reported by [`require_access`], when a command needs PipeWire.
pub(super) fn prepare_process() {
    if is_prepared() {
        return;
    }
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    let mut command = Command::new(program);
    let mut args = std::env::args_os();
    if let Some(name) = args.next() {
        command.arg0(name);
    }
    command
        .args(args)
        .env(SETTINGS, STREAM_SETTINGS)
        .env(PULSEAUDIO.0, PULSEAUDIO.1);
    for name in OVERRIDES {
        command.env_remove(name);
    }
    if std::env::var_os(LOG_LEVEL).is_none() {
        command.env(LOG_LEVEL, "0");
    }
    let _ = command.exec();
}

fn is_prepared() -> bool {
    std::env::var_os(SETTINGS).is_some_and(|value| value == STREAM_SETTINGS)
        && OVERRIDES
            .iter()
            .all(|name| std::env::var_os(name).is_none())
}

/// Fails if PipeWire cannot be used as hear needs it.
pub(super) fn require_access() -> Result<()> {
    if !is_prepared() {
        return Err(HearError::new(
            ErrorCode::Internal,
            "hear could not restart itself with its audio settings",
        )
        .with_hint("Check that hear can be read and that /proc is mounted, then retry."));
    }
    if server().is_some_and(|path| refuses(&path)) {
        return Err(HearError::new(
            ErrorCode::AccessDenied,
            "PipeWire refuses access to this user",
        )
        .with_hint("Run hear as the user of the desktop session, outside any sandbox."));
    }
    Ok(())
}

/// The socket PipeWire's client library connects to.
fn server() -> Option<PathBuf> {
    let name = std::env::var_os("PIPEWIRE_REMOTE").unwrap_or_else(|| "pipewire-0".into());
    if Path::new(&name).is_absolute() {
        return Some(name.into());
    }
    let directory =
        std::env::var_os("PIPEWIRE_RUNTIME_DIR").or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))?;
    Some(Path::new(&directory).join(name))
}

fn refuses(socket: &Path) -> bool {
    UnixStream::connect(socket).is_err_and(|error| error.kind() == ErrorKind::PermissionDenied)
}

/// Extends `alive` with the question whether a target that delivers nothing
/// certainly plays nothing.
///
/// An output always delivers frames while hear is linked to it, so nothing means
/// that the link is gone. An application that is quiet delivers nothing. One
/// that plays and still delivers nothing plays through ports hear cannot link.
pub(super) fn idle_check(alive: Alive, process: Option<u32>) -> Check {
    Arc::new(move |doubt| {
        alive()?;
        match process {
            Some(root) if !plays(root)? => {}
            _ => doubt.remain(),
        }
        Ok(())
    })
}

/// Whether a process or one of its children plays now, even if only silence.
pub(super) fn plays(root: u32) -> Result<bool> {
    let parent = |pid| process(pid).map(|process| process.parent);
    Ok(playing()?.iter().any(|&pid| descends(pid, root, parent)))
}

/// The processes that play now, by the IDs they report.
fn playing() -> Result<Vec<u32>> {
    let playing = super::discovery()?
        .processes(true, false)
        .map_err(super::audio_error)?;
    Ok(playing.iter().filter_map(CaptureTarget::pid).collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Process {
    parent: u32,
    /// Together with the ID this identifies a process for good.
    started: u64,
}

/// The running processes by ID.
struct Processes(BTreeMap<u32, Process>);

impl Processes {
    fn now() -> Self {
        let Ok(entries) = fs::read_dir("/proc") else {
            return Processes(BTreeMap::new());
        };
        Processes(
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
                .filter_map(|pid| Some((pid, process(pid)?)))
                .collect(),
        )
    }

    fn descends(&self, pid: u32, root: u32) -> bool {
        descends(pid, root, |pid| {
            self.0.get(&pid).map(|process| process.parent)
        })
    }
}

fn descends(pid: u32, root: u32, parent: impl Fn(u32) -> Option<u32>) -> bool {
    let mut seen = BTreeSet::new();
    let mut current = Some(pid);
    while let Some(pid) = current.filter(|&pid| pid > 1 && seen.insert(pid)) {
        if pid == root {
            return true;
        }
        current = parent(pid);
    }
    false
}

fn process(pid: u32) -> Option<Process> {
    parse_process(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// Reads `/proc/PID/stat`. The program's name in it may contain spaces and
/// parentheses.
fn parse_process(stat: &str) -> Option<Process> {
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_whitespace();
    Some(Process {
        parent: fields.nth(1)?.parse().ok()?,
        started: fields.nth(17)?.parse().ok()?,
    })
}

/// The processes of a recorded application.
///
/// The library never forgets which process IDs belonged to it. When the system
/// gives such an ID to a stranger, the library would record the stranger.
struct Family {
    root: Option<u32>,
    members: BTreeMap<u32, Process>,
    /// IDs of members that now belong to a stranger.
    reused: BTreeSet<u32>,
    next_check: Instant,
}

impl Family {
    fn new(root: Option<u32>) -> Self {
        Family {
            root,
            members: BTreeMap::new(),
            reused: BTreeSet::new(),
            next_check: Instant::now(),
        }
    }

    /// Fails once a stranger with the ID of a member plays. Cheap unless it is
    /// time to look again.
    fn check(&mut self) -> Result<()> {
        let Some(root) = self.root else {
            return Ok(());
        };
        let now = Instant::now();
        if now < self.next_check {
            return Ok(());
        }
        self.next_check = now + FAMILY_INTERVAL;
        self.update(root, &Processes::now());
        if self.reused.is_empty() {
            return Ok(());
        }
        // The server may hang, and the reader must go on to notice a stop.
        let playing = within(LIST_LIMIT, &CancelToken::new(), playing)?;
        if playing.iter().any(|pid| self.reused.contains(pid)) {
            return Err(HearError::new(
                ErrorCode::TargetLost,
                "Another program received the process ID of the application and plays",
            )
            .with_hint("Retry the recording."));
        }
        Ok(())
    }

    fn update(&mut self, root: u32, processes: &Processes) {
        for (&pid, &process) in &processes.0 {
            if processes.descends(pid, root) {
                self.members.insert(pid, process);
                self.reused.remove(&pid);
            } else if self
                .members
                .get(&pid)
                .is_some_and(|member| member.started != process.started)
            {
                self.reused.insert(pid);
            }
        }
        self.reused.retain(|pid| processes.0.contains_key(pid));
    }
}

/// Watches a capture for what the library does not notice.
pub(super) struct Guard {
    family: Family,
    timeline: Timeline,
}

impl Guard {
    pub(super) fn new(process: Option<u32>, rate: u32) -> Result<Self> {
        Ok(Guard {
            family: Family::new(process),
            timeline: Timeline::new(rate, process.is_none())?,
        })
    }

    /// Fails when the recording would contain something else than its target.
    pub(super) fn check(&mut self) -> Result<()> {
        self.family.check()
    }

    /// What is missing before the samples of `read`.
    pub(super) fn missing(&mut self, read: &ReadResult) -> Option<Gap> {
        self.timeline.missing(read)
    }
}

/// Whether a process can be an application. Kernel threads play nothing, but an
/// application in a sandbox can claim the process ID of one.
pub(super) fn is_application(pid: u32) -> bool {
    const KERNEL_THREADS: u32 = 2;
    pid != KERNEL_THREADS && process(pid).is_none_or(|found| found.parent != KERNEL_THREADS)
}

/// Refuses an application whose streams cannot be recognized.
///
/// PipeWire knows the owner of a stream by the process ID the application
/// reports. In a sandbox with process IDs of its own, such as Flatpak, that is
/// not its ID here and may be that of any other process.
pub(super) fn check_application(pid: u32, name: &str) -> Result<()> {
    let read = |file| fs::read_to_string(format!("/proc/{pid}/{file}")).unwrap_or_default();
    if is_sandboxed(&read("status"), &read("cgroup")) {
        return Err(HearError::new(
            ErrorCode::Unsupported,
            format!("{name} runs in a sandbox, where hear cannot tell its sound from others"),
        )
        .with_hint("Record the whole output instead, or use a version outside the sandbox."));
    }
    Ok(())
}

/// `status` lists the IDs of a process in every nested namespace. The process
/// that starts a sandbox is itself outside: Flatpak marks it in the control
/// group, and other launchers use the same program, bwrap.
fn is_sandboxed(status: &str, cgroup: &str) -> bool {
    let field = |name| status.lines().find_map(|line| line.strip_prefix(name));
    field("NSpid:").is_some_and(|ids| ids.split_whitespace().count() > 1)
        || field("Name:").is_some_and(|name| name.trim() == "bwrap")
        || cgroup.contains("/app-flatpak-")
}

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
        CapabilityError::BackendVersionTooOld { .. } => Some(
            "hear needs PipeWire 0.3.65 or later, which Ubuntu 22.10, Debian 12 and later include.",
        ),
        CapabilityError::ServerUnavailable => {
            Some("Run hear in a desktop session where PipeWire is running.")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "S 7 41 41 0 -1 4194304 1 2 3 4 5 6 7 8 20 0 1 0 98765 1000 200";

    #[test]
    fn a_process_is_read_behind_any_program_name() {
        let expected = Process {
            parent: 7,
            started: 98765,
        };
        for name in ["paplay", "a b", "x) S 9 (", ")"] {
            let found = parse_process(&format!("41 ({name}) {STAT}"));
            assert_eq!(found, Some(expected), "{name}");
        }
        assert_eq!(parse_process("41 (gone"), None);
    }

    fn processes(list: &[(u32, u32, u64)]) -> Processes {
        let process = |&(pid, parent, started)| (pid, Process { parent, started });
        Processes(list.iter().map(process).collect())
    }

    #[test]
    fn only_a_stranger_with_the_id_of_a_member_is_noticed() {
        let mut family = Family::new(Some(10));
        family.update(
            10,
            &processes(&[(10, 1, 1), (11, 10, 2), (12, 11, 3), (20, 1, 1)]),
        );
        assert_eq!(family.members.len(), 3);
        // 11 ended, so 12 now belongs to process 1. It is still the same program.
        family.update(10, &processes(&[(10, 1, 1), (12, 1, 3), (20, 1, 9)]));
        assert!(family.reused.is_empty());
        family.update(10, &processes(&[(10, 1, 1), (12, 1, 3), (11, 20, 8)]));
        assert_eq!(family.reused, BTreeSet::from([11]));
        // The application itself may receive one of its old IDs.
        family.update(10, &processes(&[(10, 1, 1), (11, 10, 9)]));
        assert!(family.reused.is_empty());
    }

    #[test]
    fn sandboxes_are_recognized() {
        let status = |name: &str, ids: &str| format!("Name:\t{name}\nNSpid:\t{ids}\nNSsid:\t1\n");
        let scope = "0::/user.slice/user@1000.service/app.slice/app-flatpak-org.mpv-7.scope\n";
        assert!(!is_sandboxed(&status("mpv", "812"), "0::/user.slice\n"));
        assert!(is_sandboxed(&status("mpv", "812\t2"), ""));
        assert!(is_sandboxed(&status("bwrap", "812"), ""));
        assert!(is_sandboxed(&status("mpv", "812"), scope));
        assert!(!is_sandboxed("", ""));
    }

    #[test]
    fn this_process_descends_from_its_parent_only() {
        let own = std::process::id();
        let processes = Processes::now();
        let parent = processes.0[&own].parent;
        assert!(processes.descends(own, own));
        assert!(parent <= 1 || processes.descends(own, parent));
        assert!(!processes.descends(parent, own));
        assert!(is_application(own));
        assert!(!is_application(2));
    }
}
