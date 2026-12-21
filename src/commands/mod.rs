//! One module per group of commands.

pub mod media;
pub mod record;
pub mod targets;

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
