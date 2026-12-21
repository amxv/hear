//! `hear record`, also reached by `hear` and `hear SECONDS`.

use std::path::{Path, PathBuf};

use hear_core::{
    CancelToken, CaptureTarget, Destination, ErrorCode, HearError, RecordObserver, RecordRequest,
    Result, StreamFormat, record, session,
};

use crate::cli::RecordArgs;
use crate::output::Output;

pub fn run(args: &RecordArgs, output: &Output) -> Result<()> {
    let channels = if args.stereo { 2 } else { 1 };
    let destination = match &args.output {
        Some(path) => Destination::File(absolute(path)?),
        None => Destination::Automatic {
            dir: absolute(&std::env::temp_dir())?,
        },
    };
    let request = RecordRequest::new(args.duration, channels, destination)?;
    let cancel = cancel_on_signal()?;
    let staging = request.prepare()?;
    let mut session = session::open(&args.target.selector())?;
    let mut announce = Announce(*output);
    let report = record::record(&request, staging, session.as_mut(), &cancel, &mut announce)?;
    output.report(&report)
}

struct Announce(Output);

impl RecordObserver for Announce {
    fn ready(
        &mut self,
        target: &CaptureTarget,
        source: StreamFormat,
        request: &RecordRequest,
    ) -> Result<()> {
        self.0.ready(target, source, request)
    }
}

/// Results name files by absolute path in JSON, so paths must be Unicode.
fn absolute(path: &Path) -> Result<PathBuf> {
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

/// Ctrl-C, SIGTERM and SIGHUP cancel the recording and remove staged files.
fn cancel_on_signal() -> Result<CancelToken> {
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
