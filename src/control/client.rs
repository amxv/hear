//! The other end: what `status`, `last` and `stop` ask a running watch.

use std::time::Duration;

use hear_core::history::{Excerpt, HISTORY_CHANNELS};
use hear_core::{CancelToken, CaptureTarget, ErrorCode, HearError, Result, StreamFormat};

use super::link::{Link, Silence};
use super::{Reply, Request, decode, encode, endpoint};
use crate::events::{WatchSummary, Watching};

/// How long a watch may take to answer, and to end.
const ANSWER_LIMIT: Duration = Duration::from_secs(4);
const STOP_LIMIT: Duration = Duration::from_secs(12);
/// How long samples may stay away. Another client can be served first.
const SAMPLES_LIMIT: Duration = Duration::from_secs(25);

/// What the running watch holds, or `None` when none runs.
pub fn status(cancel: &CancelToken) -> Result<Option<Watching>> {
    let Some((_, reply)) = ask(Request::Status, cancel)? else {
        return Ok(None);
    };
    match reply {
        Reply::Status(status) => Ok(Some(status)),
        other => Err(unexpected(other)),
    }
}

/// Ends the running watch. It has released its source when this returns.
pub fn stop(cancel: &CancelToken) -> Result<WatchSummary> {
    let (_, reply) = ask(Request::Stop, cancel)?.ok_or_else(not_watching)?;
    match reply {
        Reply::Stopped(summary) => Ok(summary),
        other => Err(unexpected(other)),
    }
}

/// The newest `frames` frames of the running watch, and where they come from.
pub fn last(frames: u64, cancel: &CancelToken) -> Result<(Excerpt, (CaptureTarget, StreamFormat))> {
    let (mut link, reply) = ask(Request::Last { frames }, cancel)?.ok_or_else(not_watching)?;
    let head = match reply {
        Reply::Excerpt(head) if head.frames == frames => head,
        other => return Err(unexpected(other)),
    };
    let wanted = frames as usize * usize::from(HISTORY_CHANNELS);
    let mut samples = Vec::with_capacity(wanted);
    // A sample can arrive in two parts.
    let mut bytes = Vec::new();
    while samples.len() < wanted {
        let more = link.receive(SAMPLES_LIMIT, cancel);
        bytes.extend(more.map_err(unanswered)?);
        let whole = bytes.len() / 2 * 2;
        let (pairs, _) = bytes.as_chunks::<2>();
        samples.extend(pairs.iter().map(|&pair| i16::from_le_bytes(pair)));
        bytes.drain(..whole);
    }
    samples.truncate(wanted);
    let excerpt = Excerpt::from_samples(samples, head.start_frame);
    Ok((excerpt, (head.target, head.source)))
}

/// Sends a request and receives the reply. `None` when no watch runs.
fn ask(request: Request, cancel: &CancelToken) -> Result<Option<(Link, Reply)>> {
    let Some(stream) = endpoint::connect()? else {
        return Ok(None);
    };
    let limit = match request {
        Request::Stop => STOP_LIMIT,
        _ => ANSWER_LIMIT,
    };
    let mut link = Link::new(stream, ())?;
    if !link.send(encode(request)?) {
        return Err(unanswered(Silence::Closed));
    }
    let line = link.receive_line(limit, cancel);
    match decode(&line.map_err(unanswered)?)? {
        Reply::Refused(refusal) => Err(refusal.into()),
        reply => Ok(Some((link, reply))),
    }
}

fn not_watching() -> HearError {
    HearError::new(ErrorCode::NotWatching, "No watch is running")
        .with_hint("Sound that already played cannot be saved now. `hear watch` remembers it from its start until `hear stop`, and listens all that time, so start it only if the user wants that.")
}

fn unanswered(silence: Silence) -> HearError {
    match silence {
        Silence::Cancelled => HearError::new(ErrorCode::Interrupted, "Interrupted"),
        Silence::TimedOut => HearError::new(ErrorCode::Timeout, "The watch did not answer in time")
            .with_hint("Check that its process is not suspended, or end it and start it again."),
        Silence::Closed => HearError::new(
            ErrorCode::BrokenSource,
            "The watch ended or was too busy to answer",
        )
        .with_hint("Check it with `hear status` and try again."),
    }
}

fn unexpected(reply: Reply) -> HearError {
    HearError::new(
        ErrorCode::Internal,
        format!("The watch gave an unexpected answer: {reply:?}"),
    )
}
