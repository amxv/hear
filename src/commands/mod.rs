//! One module per group of commands.

pub mod listen;
pub mod media;
pub mod monitor;
pub mod record;
pub mod stream;
pub mod targets;

use std::fs::File;
use std::path::{Path, PathBuf};

use hear_core::{CancelToken, ErrorCode, HearError, Result};

/// Results name files by absolute path in JSON, so paths must be Unicode.
pub fn absolute(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path)
        .map_err(|error| HearError::invalid(format!("Invalid path {}: {error}", path.display())))?;
    if path.to_str().is_none() {
        return Err(
            HearError::invalid(format!("{} is not valid Unicode", path.display()))
                .with_hint("Choose a path with a Unicode name."),
        );
    }
    Ok(path)
}

/// Standard output without the buffer and lock of [`std::io::stdout`], which a
/// blocked write would hold until the reader goes away.
pub fn stdout_file() -> Result<File> {
    #[cfg(unix)]
    let duplicate = std::os::fd::AsFd::as_fd(&std::io::stdout()).try_clone_to_owned();
    #[cfg(windows)]
    let duplicate =
        std::os::windows::io::AsHandle::as_handle(&std::io::stdout()).try_clone_to_owned();
    duplicate
        .map(File::from)
        .map_err(|error| HearError::io("Cannot open standard output", &error))
}

/// Ctrl-C, SIGTERM and SIGHUP cancel the command and remove staged files.
pub fn cancel_on_signal() -> Result<CancelToken> {
    let cancel = CancelToken::new();
    let handler = cancel.clone();
    ctrlc::set_handler(move || handler.cancel()).map_err(|error| {
        HearError::new(
            ErrorCode::Internal,
            format!("Cannot install the interrupt handler: {error}"),
        )
    })?;
    Ok(cancel)
}
