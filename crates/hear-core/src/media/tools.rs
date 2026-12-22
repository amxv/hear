//! Finding and running FFmpeg and ffprobe.
//!
//! Children get an argument list, never a shell command, and an absolute
//! program path. Their output is read while they run and kept only up to a
//! limit. A child is always waited for: when its owner drops it early, for
//! example on cancellation, it is killed first.

use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel, sync_channel};
use std::time::Duration;

use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};

/// How often a waiting owner looks at its cancellation token.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Bytes kept of each output stream. The rest is read and dropped.
const KEPT_OUTPUT: usize = 256 * 1024;

const INSTALL: &str = if cfg!(target_os = "macos") {
    "Install FFmpeg, for example with `brew install ffmpeg`, and retry."
} else if cfg!(windows) {
    "Install FFmpeg, for example with `winget install Gyan.FFmpeg`, open a new terminal and retry."
} else {
    "Install FFmpeg with your package manager, for example `sudo apt install ffmpeg`, and retry."
};

/// A program found on the PATH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tool(PathBuf);

impl Tool {
    pub(super) fn ffmpeg() -> Result<Tool> {
        Tool::find("ffmpeg")
    }

    pub(super) fn ffprobe() -> Result<Tool> {
        Tool::find("ffprobe")
    }

    /// Relative PATH entries are skipped, so the working directory never
    /// decides which program runs.
    fn find(name: &str) -> Result<Tool> {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(&file))
            .find(|path| is_program(path))
            .map(Tool)
            .ok_or_else(|| {
                HearError::new(
                    ErrorCode::MissingDependency,
                    format!("{name} was not found on the PATH"),
                )
                .with_hint(INSTALL)
            })
    }

    /// A command without a terminal, input or environment surprises.
    pub(super) fn command(&self) -> Command {
        let mut command = Command::new(&self.0);
        command
            .env_remove("FFREPORT")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        detach(&mut command);
        command
    }
}

#[cfg(unix)]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

/// Ctrl-C reaches hear alone, which then stops the child itself.
#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    command.creation_flags(CREATE_NEW_PROCESS_GROUP);
}

/// A child that has ended.
#[derive(Debug)]
pub(super) struct Finished {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Finished {
    /// The first thing the program complained about, without its prefix.
    pub(super) fn complaint(&self) -> String {
        self.stderr
            .lines()
            .map(|line| match line.trim() {
                line if line.starts_with('[') => {
                    line.split_once("] ").map_or(line, |(_, rest)| rest)
                }
                line => line,
            })
            .find(|line| !line.is_empty())
            .map_or_else(|| self.status.to_string(), str::to_owned)
    }
}

/// A running child.
pub(super) struct Running {
    child: Child,
    stdout: Receiver<Vec<u8>>,
    stderr: Receiver<Vec<u8>>,
    done: bool,
}

impl Running {
    pub(super) fn start(command: Command) -> Result<Running> {
        let mut child = spawn(command)?;
        let stdout = collect(child.stdout.take());
        Ok(Running::new(child, stdout))
    }

    /// Starts a child whose output the caller takes in pieces as it arrives.
    /// The pieces end when the output does.
    pub(super) fn start_streaming(command: Command) -> Result<(Running, Receiver<Vec<u8>>)> {
        let mut child = spawn(command)?;
        let pieces = forward(child.stdout.take());
        Ok((Running::new(child, channel().1), pieces))
    }

    fn new(mut child: Child, stdout: Receiver<Vec<u8>>) -> Running {
        let stderr = collect(child.stderr.take());
        Running {
            child,
            stdout,
            stderr,
            done: false,
        }
    }

    pub(super) fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    /// Waits for the child to end by itself.
    pub(super) fn wait(mut self, cancel: &CancelToken) -> Result<Finished> {
        let stderr = output(&self.stderr, cancel)?;
        let stdout = output(&self.stdout, cancel)?;
        let status = self
            .child
            .wait()
            .map_err(|error| HearError::io("Cannot wait for FFmpeg", &error))?;
        self.done = true;
        Ok(Finished {
            status,
            stdout,
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Runs a command to its end.
pub(super) fn run(command: Command, cancel: &CancelToken) -> Result<Finished> {
    Running::start(command)?.wait(cancel)
}

fn spawn(mut command: Command) -> Result<Child> {
    command.spawn().map_err(|error| {
        let program = Path::new(command.get_program()).display().to_string();
        HearError::new(
            ErrorCode::MissingDependency,
            format!("Cannot run {program}: {error}"),
        )
        .with_hint(INSTALL)
    })
}

/// Reads a stream on a thread and passes it on, a few pieces ahead.
fn forward(stream: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (sender, receiver) = sync_channel(4);
    if let Some(mut stream) = stream {
        std::thread::spawn(move || {
            let mut buffer = vec![0; 1 << 16];
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        if sender.send(buffer[..read].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        });
    }
    receiver
}

/// The next piece of a stream, or `None` at its end.
pub(super) fn next_piece(
    pieces: &Receiver<Vec<u8>>,
    cancel: &CancelToken,
) -> Result<Option<Vec<u8>>> {
    loop {
        if cancel.is_cancelled() {
            return Err(HearError::new(ErrorCode::Interrupted, "Interrupted"));
        }
        match pieces.recv_timeout(POLL_INTERVAL) {
            Ok(piece) => return Ok(Some(piece)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
        }
    }
}

/// Reads a stream to its end on a thread and sends what was kept.
fn collect(stream: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (sender, receiver) = channel();
    if let Some(mut stream) = stream {
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            let mut buffer = [0; 8192];
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        let room = KEPT_OUTPUT - kept.len();
                        kept.extend_from_slice(&buffer[..read.min(room)]);
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = sender.send(kept);
        });
    }
    receiver
}

/// A stream ends when the child does, so this is also the wait for the child.
fn output(stream: &Receiver<Vec<u8>>, cancel: &CancelToken) -> Result<Vec<u8>> {
    loop {
        if cancel.is_cancelled() {
            return Err(interrupted());
        }
        match stream.recv_timeout(POLL_INTERVAL) {
            Ok(kept) => return Ok(kept),
            Err(RecvTimeoutError::Timeout) => {}
            // The child has no such stream.
            Err(RecvTimeoutError::Disconnected) => return Ok(Vec::new()),
        }
    }
}

pub(super) fn interrupted() -> HearError {
    HearError::new(ErrorCode::Interrupted, "Interrupted; nothing was saved")
        .with_hint("Run the command again.")
}

/// Explains why FFmpeg failed when the reason is not about the input.
pub(super) fn environment_error(finished: &Finished) -> Option<HearError> {
    if let Some((_, rest)) = finished.stderr.split_once("Unknown encoder '") {
        let encoder = rest.split('\'').next().unwrap_or_default();
        return Some(missing_encoder(encoder));
    }
    if finished.stderr.contains("No space left on device") {
        return Some(
            HearError::new(ErrorCode::IoError, "The disk is full")
                .with_hint("Free disk space and retry."),
        );
    }
    None
}

pub(super) fn missing_encoder(encoder: &str) -> HearError {
    HearError::new(
        ErrorCode::MissingDependency,
        format!("The installed FFmpeg has no {encoder} encoder"),
    )
    .with_hint("Choose another output format such as .wav or .flac, or install a complete FFmpeg.")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    fn shell(script: &str) -> Command {
        let mut command = Tool(PathBuf::from("/bin/sh")).command();
        command.args(["-c", script]).stdout(Stdio::piped());
        command
    }

    #[test]
    fn keeps_bounded_output_and_the_status() {
        let script = "head -c 1000000 /dev/zero; echo '[x @ 0x1] bad file' >&2; exit 3";
        let finished = run(shell(script), &CancelToken::new()).unwrap();
        assert_eq!(finished.status.code(), Some(3));
        assert_eq!(finished.stdout.len(), KEPT_OUTPUT);
        assert_eq!(finished.complaint(), "bad file");
    }

    #[test]
    fn cancellation_kills_and_reaps_the_child() {
        let cancel = CancelToken::new();
        let running = Running::start(shell("echo $$; exec sleep 60")).unwrap();
        let pid = running.child.id();
        cancel.cancel();
        let started = Instant::now();
        let error = running.wait(&cancel).unwrap_err();
        assert_eq!(error.code, ErrorCode::Interrupted);
        assert!(started.elapsed() < Duration::from_secs(5));
        let alive = Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(!alive.success(), "process {pid} is still there");
    }
}
