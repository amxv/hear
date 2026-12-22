//! `hear record`, also reached by `hear` and `hear SECONDS`.

use hear_core::{
    CaptureTarget, Destination, Length, Observer, RecordRequest, Result, StreamFormat, record,
    session,
};

use super::{absolute, cancel_on_signal};
use crate::Outcome;
use crate::cli::RecordArgs;
use crate::events::{Event, Moment, Ready};
use crate::output::Output;
use crate::text;

pub fn run(args: &RecordArgs, output: Output) -> Result<Outcome> {
    let channels = if args.stereo { 2 } else { 1 };
    let (seconds, path) = args.take()?;
    let destination = match path {
        Some(path) => Destination::File(absolute(&path)?),
        None => Destination::Automatic {
            dir: absolute(&std::env::temp_dir())?,
        },
    };
    let length = match (seconds, args.until_silence) {
        (_, Some(silence)) => Length::UntilSilence {
            silence,
            timeout: args.timeout,
            threshold: args.threshold_db,
        },
        (seconds, None) => Length::Fixed(seconds.unwrap_or_default()),
    };
    let request = RecordRequest::new(length, channels, destination)?;
    let cancel = cancel_on_signal()?;
    let prepared = request.prepare(&cancel)?;
    let mut session = session::open(&args.target.selector(), &cancel)?;
    let mut progress = Progress { output, request };
    let report = record::record(
        &progress.request.clone(),
        prepared,
        session.as_mut(),
        &cancel,
        &mut progress,
    )?;
    output.result(&report, text::recording).map_err(|error| {
        // The recording exists even when its description cannot be delivered.
        error.with_committed(report.clips.iter().map(|clip| clip.path.clone()).collect())
    })?;
    Ok(Outcome::Success)
}

struct Progress {
    output: Output,
    request: RecordRequest,
}

impl Observer for Progress {
    fn ready(&mut self, target: &CaptureTarget, source: StreamFormat) -> Result<()> {
        let mut ready = Ready::saving(target, source, self.request.channels);
        let notice = match self.request.length {
            Length::Fixed(seconds) => {
                ready.requested_seconds = Some(seconds);
                format!("Recording {seconds} s from {}", target.name)
            }
            Length::UntilSilence {
                silence, timeout, ..
            } => {
                ready.timeout_seconds = Some(timeout);
                format!(
                    "Waiting for sound from {}, then recording until {silence} s of silence",
                    target.name
                )
            }
        };
        self.output
            .notice(&format!("{notice}. Press Ctrl-C to cancel."));
        self.output.event(&Event::Ready(ready))
    }

    fn sound(&mut self, at_seconds: f64) -> Result<()> {
        self.output.event(&Event::Sound(Moment { at_seconds }))
    }

    fn quiet(&mut self, at_seconds: f64) -> Result<()> {
        self.output.event(&Event::Quiet(Moment { at_seconds }))
    }
}
