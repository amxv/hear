//! `hear watch`, and `status`, `last` and `stop`, which reach a running one.

use std::sync::Arc;

use hear_core::pump::Pump;
use hear_core::time::seconds_to_frames;
use hear_core::{
    CancelToken, CaptureTarget, Destination, ErrorCode, HearError, History, MIN_RECORD_SECONDS,
    OUTPUT_SAMPLE_RATE, Observer, Result, StreamFormat, history, session,
};

use super::{DRAIN_LIMIT, absolute, cancel_on_signal, fail, stdout_file};
use crate::cli::{LastArgs, WatchArgs};
use crate::control::{self, Server};
use crate::events::{Event, Loss, Ready, WatchStatus};
use crate::output::{Output, complete_event, json_line};
use crate::{Outcome, hangup, text};

/// Bytes of events that may wait for the reader.
const QUEUE_BYTES: usize = 64 * 1024;

pub fn run(args: &WatchArgs, output: Output) -> Result<Outcome> {
    let history = Arc::new(History::new(args.buffer)?);
    let cancel = cancel_on_signal()?;
    // Who reads events is there to see the recorder. Without them, nobody has to.
    let unread = CancelToken::new();
    if output == Output::Events {
        hangup::watch(stdout_file()?, unread.clone(), cancel.clone())?;
    }
    // Before the source opens, so that a second watch never listens.
    let claim = control::claim().map_err(|error| describe(error, &cancel))?;
    let mut session = session::open(&args.target.selector(), &cancel)?;
    let server = Server::start(
        claim,
        Arc::clone(&history),
        (session.target().clone(), session.format()),
        cancel.clone(),
    )?;
    let mut keeper = Keeper {
        output,
        pump: Pump::start(stdout_file()?, QUEUE_BYTES)?,
        buffer_seconds: history.seconds(),
    };
    let Err(error) = history::watch(session.as_mut(), &history, &cancel, &mut keeper);
    // The source is released, and clients that wait for that can be told.
    let ending = server.finish();
    if unread.is_cancelled() {
        return Ok(Outcome::Success);
    }
    if ending.stopped {
        if output == Output::Events {
            let _ = keeper.pump.offer(complete_event(&ending.summary)?, false);
            let _ = keeper.pump.finish(DRAIN_LIMIT);
        } else {
            output.result(&ending.summary, text::watched)?;
        }
        return Ok(Outcome::Success);
    }
    let error = if ending.unreachable {
        HearError::new(
            ErrorCode::IoError,
            "The files through which other commands reach this watch were removed",
        )
        .with_hint("Start the watch again.")
        .with_target(ending.summary.target)
    } else {
        error
    };
    fail(output, keeper.pump, error)
}

/// Names the watch that is already running, if it answers.
fn describe(error: HearError, cancel: &CancelToken) -> HearError {
    if error.code != ErrorCode::AlreadyWatching {
        return error;
    }
    let Ok(Some(watch)) = control::status(cancel) else {
        return error;
    };
    let message = format!(
        "A watch of {} is already running (process {})",
        watch.summary.target.name, watch.summary.pid
    );
    let mut described =
        HearError::new(error.code, message).with_target(watch.summary.target.clone());
    if let Some(hint) = &error.hint {
        described = described.with_hint(hint);
    }
    described
}

/// Says what the watch does. Whether anyone still reads that is not its concern,
/// see [`hangup`].
struct Keeper {
    output: Output,
    pump: Pump,
    buffer_seconds: f64,
}

impl Keeper {
    fn print(&self, event: &Event) -> Result<()> {
        if self.output == Output::Events {
            let _ = self.pump.offer(json_line(event)?, false);
        }
        Ok(())
    }
}

impl Observer for Keeper {
    fn ready(&mut self, target: &CaptureTarget, source: StreamFormat) -> Result<()> {
        self.output.notice(&format!(
            "Listening to {} and keeping the last {} s in memory.\nSave some of it with `hear last SECONDS`. Press Ctrl-C or run `hear stop` to end.",
            target.name, self.buffer_seconds
        ));
        self.print(&Event::Ready(Ready {
            buffer_seconds: Some(self.buffer_seconds),
            ..Ready::saving(target, source, history::HISTORY_CHANNELS)
        }))
    }

    fn loss(&mut self, at_seconds: f64, frames: Option<u64>) -> Result<()> {
        self.output.notice(&format!(
            "Audio was lost at {at_seconds:.2} s. The history starts again from there."
        ));
        self.print(&Event::Loss(Loss { at_seconds, frames }))
    }
}

pub fn status(output: Output) -> Result<Outcome> {
    let watch = control::status(&cancel_on_signal()?)?;
    let status = WatchStatus {
        watching: watch.is_some(),
        watch,
    };
    output.result(&status, text::status)?;
    Ok(Outcome::Success)
}

pub fn stop(output: Output) -> Result<Outcome> {
    let summary = control::stop(&cancel_on_signal()?)?;
    output.result(&summary, text::watched)?;
    Ok(Outcome::Success)
}

pub fn last(args: &LastArgs, output: Output) -> Result<Outcome> {
    if !(MIN_RECORD_SECONDS..=history::MAX_HISTORY_SECONDS).contains(&args.seconds) {
        return Err(HearError::invalid(format!(
            "A watch can give {MIN_RECORD_SECONDS} to {} seconds, got {}",
            history::MAX_HISTORY_SECONDS,
            args.seconds
        ))
        .with_hint("Choose a length such as 15, 30s or 1:30."));
    }
    let channels = if args.stereo { 2 } else { 1 };
    let destination = match &args.output {
        Some(path) => Destination::File(absolute(path)?),
        None => Destination::Automatic {
            dir: absolute(&std::env::temp_dir())?,
        },
    };
    let cancel = cancel_on_signal()?;
    let prepared = destination.prepare(channels, &cancel)?;
    let frames = seconds_to_frames(args.seconds, OUTPUT_SAMPLE_RATE);
    let (excerpt, origin) = control::last(frames, &cancel)?;
    let report = excerpt.save(prepared, channels, origin, &cancel)?;
    output.result(&report, text::recording).map_err(|error| {
        // The recording exists even when its description cannot be delivered.
        error.with_committed(report.clips.iter().map(|clip| clip.path.clone()).collect())
    })?;
    Ok(Outcome::Success)
}
