//! `hear record`, also reached by `hear` and `hear SECONDS`.

use hear_core::{
    CaptureTarget, Destination, RecordObserver, RecordRequest, Result, StreamFormat, record,
    session,
};

use super::{absolute, cancel_on_signal};
use crate::Outcome;
use crate::cli::RecordArgs;
use crate::events::{Event, Ready};
use crate::output::Output;
use crate::text;

pub fn run(args: &RecordArgs, output: Output) -> Result<Outcome> {
    let channels = if args.stereo { 2 } else { 1 };
    let destination = match &args.output {
        Some(path) => Destination::File(absolute(path)?),
        None => Destination::Automatic {
            dir: absolute(&std::env::temp_dir())?,
        },
    };
    let request = RecordRequest::new(args.duration, channels, destination)?;
    let cancel = cancel_on_signal()?;
    let prepared = request.prepare(&cancel)?;
    let mut session = session::open(&args.target.selector())?;
    let mut announce = Announce(output);
    let report = record::record(&request, prepared, session.as_mut(), &cancel, &mut announce)?;
    output.result(&report, text::recording).map_err(|error| {
        // The recording exists even when its description cannot be delivered.
        error.with_committed(report.clips.iter().map(|clip| clip.path.clone()).collect())
    })?;
    Ok(Outcome::Success)
}

struct Announce(Output);

impl RecordObserver for Announce {
    fn ready(
        &mut self,
        target: &CaptureTarget,
        source: StreamFormat,
        request: &RecordRequest,
    ) -> Result<()> {
        self.0.notice(&format!(
            "Recording {} s from {}. Press Ctrl-C to cancel.",
            request.seconds, target.name
        ));
        self.0
            .event(&Event::Ready(Ready::recording(target, source, request)))
    }
}
