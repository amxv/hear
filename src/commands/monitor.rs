//! `hear monitor`.

use std::time::Duration;

use hear_core::live::LevelReading;
use hear_core::pump::{Pump, Reader};
use hear_core::{
    CancelToken, CaptureTarget, ErrorCode, Observer, Result, StreamFormat, listen, session,
};

use super::{cancel_on_signal, stdout_file};
use crate::Outcome;
use crate::cli::MonitorArgs;
use crate::events::{Event, Loss, Moment, Ready};
use crate::output::{Output, error_event, json_line};
use crate::text;

/// Bytes that may wait for the reader: some 200 levels of two channels.
const QUEUE_BYTES: usize = 64 * 1024;
/// How long the reader may take for what is left at the end, and after Ctrl-C.
const DRAIN_LIMIT: Duration = Duration::from_secs(5);
const INTERRUPT_LIMIT: Duration = Duration::from_millis(500);

pub fn run(args: &MonitorArgs, output: Output) -> Result<Outcome> {
    let cancel = cancel_on_signal()?;
    let mut session = session::open(&args.target.selector())?;
    let mut meter = Meter {
        output,
        pump: Pump::start(stdout_file()?, QUEUE_BYTES)?,
        closed: CancelToken::new(),
        cancel: cancel.clone(),
    };
    let Err(error) = listen::monitor(session.as_mut(), args.threshold_db, &cancel, &mut meter);
    if meter.closed.is_cancelled() {
        return Ok(Outcome::Success);
    }
    let limit = match error.code {
        ErrorCode::Interrupted => INTERRUPT_LIMIT,
        _ => DRAIN_LIMIT,
    };
    if output == Output::Events {
        // The reader may be blocked, so this cannot be written directly.
        let sent = meter.pump.offer(error_event(&error)?, false);
        if sent.and_then(|_| meter.pump.finish(limit)).is_err() {
            Output::Human.failure(&error);
        }
        return Ok(Outcome::Reported(error.code));
    }
    let _ = meter.pump.finish(limit);
    Err(error)
}

struct Meter {
    output: Output,
    pump: Pump,
    /// Set when the reader is gone, which ends the command as a success.
    closed: CancelToken,
    cancel: CancelToken,
}

impl Meter {
    /// Prints an event as JSON, or as `text` for people.
    fn print(&self, event: &Event, text: String, replaceable: bool) -> Result<()> {
        let line = match self.output {
            Output::Events => json_line(event)?,
            _ => text.into_bytes(),
        };
        if self.pump.offer(line, replaceable)? == Reader::Gone {
            self.closed.cancel();
            self.cancel.cancel();
        }
        Ok(())
    }
}

impl Observer for Meter {
    fn ready(&mut self, target: &CaptureTarget, source: StreamFormat) -> Result<()> {
        self.output.notice(&format!(
            "Listening to {}. Press Ctrl-C to stop.",
            target.name
        ));
        if self.output == Output::Events {
            let ready = Event::Ready(Ready::new(target, source));
            return self.print(&ready, String::new(), false);
        }
        Ok(())
    }

    fn sound(&mut self, at_seconds: f64) -> Result<()> {
        let text = text::moment(at_seconds, "sound");
        self.print(&Event::Sound(Moment { at_seconds }), text, true)
    }

    fn quiet(&mut self, at_seconds: f64) -> Result<()> {
        let text = text::moment(at_seconds, "quiet");
        self.print(&Event::Quiet(Moment { at_seconds }), text, true)
    }

    fn level(&mut self, reading: &LevelReading) -> Result<()> {
        self.print(&Event::Level(reading.into()), text::level(reading), true)
    }

    fn loss(&mut self, at_seconds: f64, frames: Option<u64>) -> Result<()> {
        let text = text::moment(at_seconds, "audio was lost");
        self.print(&Event::Loss(Loss { at_seconds, frames }), text, false)
    }
}
