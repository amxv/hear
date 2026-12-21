//! `hear info`, `hear cut` and `hear convert`.

use std::ffi::OsString;
use std::path::Path;

use hear_core::media::{self, Exported, Range};
use hear_core::{HearError, Result, sink, time};

use super::{absolute, cancel_on_signal};
use crate::Outcome;
use crate::cli::{ConvertArgs, CutArgs, InfoArgs};
use crate::output::Output;
use crate::text;

pub fn info(args: &InfoArgs, output: Output) -> Result<Outcome> {
    let input = absolute(&args.input)?;
    let info = media::info(&input, &cancel_on_signal()?)?;
    output.result(&info, text::info)?;
    Ok(Outcome::Success)
}

pub fn cut(args: &CutArgs, output: Output) -> Result<Outcome> {
    let input = absolute(&args.input)?;
    let ranges = ranges(&args.ranges)?;
    finish(&media::cut(&input, &ranges, &cancel_on_signal()?)?, output)
}

pub fn convert(args: &ConvertArgs, output: Output) -> Result<Outcome> {
    let input = absolute(&args.input)?;
    let destination = absolute(&args.output)?;
    let saved = media::convert(&input, &destination, &cancel_on_signal()?)?;
    finish(&saved, output)
}

fn finish(saved: &Exported, output: Output) -> Result<Outcome> {
    output.result(saved, text::exported).map_err(|error| {
        // The files exist even when their description cannot be delivered.
        error.with_committed(saved.clips.iter().map(|clip| clip.path.clone()).collect())
    })?;
    Ok(Outcome::Success)
}

/// Reads `START END` or one or more `START END OUTPUT`.
fn ranges(values: &[OsString]) -> Result<Vec<Range>> {
    if let [start, end] = values {
        return Ok(vec![Range {
            start: seconds(start)?,
            end: seconds(end)?,
            output: sink::automatic_path(&absolute(&std::env::temp_dir())?),
        }]);
    }
    let (triples, rest) = values.as_chunks::<3>();
    let incomplete = match rest {
        [] => None,
        [start] => Some(format!("The range starting at {start:?} has no end")),
        [start, end, ..] => Some(format!("The range from {start:?} to {end:?} has no output")),
    };
    if let Some(message) = incomplete {
        return Err(HearError::invalid(message)
            .with_hint("Give START END OUTPUT for every range. A single range needs no OUTPUT."));
    }
    triples
        .iter()
        .map(|[start, end, path]| {
            Ok(Range {
                start: seconds(start)?,
                end: seconds(end)?,
                output: absolute(Path::new(path))?,
            })
        })
        .collect()
}

fn seconds(value: &OsString) -> Result<f64> {
    time::parse_seconds(&value.to_string_lossy())
}
