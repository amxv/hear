//! `hear stream`. Its standard output carries samples and nothing else.

use std::io::{self, IsTerminal};

use hear_core::pump::Pump;
use hear_core::stream::{STREAM_QUEUE_BYTES, stream};
use hear_core::{CaptureTarget, HearError, Observer, Result, StreamFormat, session};

use super::{cancel_on_signal, stdout_file};
use crate::Outcome;
use crate::cli::{PcmFormat, StreamArgs};
use crate::output::Output;

pub fn run(args: &StreamArgs) -> Result<Outcome> {
    let PcmFormat::F32le = args.format;
    if io::stdout().is_terminal() {
        return Err(
            HearError::invalid("Raw samples cannot be shown in a terminal").with_hint(
                "Pipe them to a program, such as `hear stream | my-analyzer`, or use `hear record`.",
            ),
        );
    }
    let cancel = cancel_on_signal()?;
    let mut session = session::open(&args.target.selector(), &cancel)?;
    let pump = Pump::start(stdout_file()?, STREAM_QUEUE_BYTES)?;
    stream(session.as_mut(), pump, &cancel, &mut Notice)?;
    Ok(Outcome::Success)
}

struct Notice;

impl Observer for Notice {
    fn ready(&mut self, target: &CaptureTarget, _source: StreamFormat) -> Result<()> {
        Output::Human.notice(&format!("Streaming {}. Press Ctrl-C to stop.", target.name));
        Ok(())
    }
}
