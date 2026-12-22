//! `hear wait` and `hear assert`.

use hear_core::listen::{self, Claim};
use hear_core::{CancelToken, CaptureTarget, Observer, Result, StreamFormat, session};

use super::{absolute, cancel_on_signal};
use crate::Outcome;
use crate::cli::{AssertArgs, WaitArgs};
use crate::events::{Assertion, Detection, Event, Moment, Ready, Verdict};
use crate::output::Output;
use crate::text;

pub fn wait(args: &WaitArgs, output: Output) -> Result<Outcome> {
    listen::check_limit(args.timeout)?;
    let cancel = cancel_on_signal()?;
    let mut session = session::open(&args.target.selector(), &cancel)?;
    let source = session.format();
    let mut progress = Progress {
        output,
        limit: args.timeout,
        notice: "Waiting for sound from",
    };
    let heard = listen::wait(
        session.as_mut(),
        args.timeout,
        args.threshold_db,
        &cancel,
        &mut progress,
    )?;
    let detection = Detection {
        target: session.target(),
        source,
        at_seconds: heard.at_seconds,
        seconds: heard.seconds,
        channels: &heard.channels,
    };
    output.result(&detection, text::detection)?;
    Ok(Outcome::Success)
}

pub fn assert(args: &AssertArgs, output: Output) -> Result<Outcome> {
    let (assertion, claim) = if args.audible {
        (Assertion::Audible, Claim::Audible(args.threshold_db))
    } else {
        (Assertion::NoClipping, Claim::NoClipping)
    };
    let path = args.input.as_deref().map(absolute).transpose()?;
    let (tested, target) = match &path {
        Some(path) => {
            let tested = listen::test_file(path, claim, &cancel_on_signal()?)?;
            (tested, None)
        }
        None => {
            listen::check_limit(args.within)?;
            let (tested, target) = test_live(args, claim, output, &cancel_on_signal()?)?;
            (tested, Some(target))
        }
    };
    let verdict = Verdict {
        assertion,
        passed: tested.holds,
        at_seconds: tested.at_seconds,
        seconds: tested.seconds,
        channels: &tested.channels,
        target: target.as_ref(),
        path: path.as_ref(),
    };
    output.result(&verdict, text::verdict)?;
    Ok(if tested.holds {
        Outcome::Success
    } else {
        Outcome::Negative
    })
}

fn test_live(
    args: &AssertArgs,
    claim: Claim,
    output: Output,
    cancel: &CancelToken,
) -> Result<(listen::Tested, CaptureTarget)> {
    let mut session = session::open(&args.target.selector(), cancel)?;
    let mut progress = Progress {
        output,
        limit: args.within,
        notice: "Listening to",
    };
    let tested = listen::test_live(session.as_mut(), claim, args.within, cancel, &mut progress)?;
    Ok((tested, session.target().clone()))
}

struct Progress {
    output: Output,
    limit: f64,
    notice: &'static str,
}

impl Observer for Progress {
    fn ready(&mut self, target: &CaptureTarget, source: StreamFormat) -> Result<()> {
        self.output.notice(&format!(
            "{} {} for up to {} s. Press Ctrl-C to cancel.",
            self.notice, target.name, self.limit
        ));
        self.output.event(&Event::Ready(Ready {
            timeout_seconds: Some(self.limit),
            ..Ready::new(target, source)
        }))
    }

    fn sound(&mut self, at_seconds: f64) -> Result<()> {
        self.output.event(&Event::Sound(Moment { at_seconds }))
    }
}
