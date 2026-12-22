//! Cutting and converting with one FFmpeg process.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use super::format::Format;
use super::tools::{Finished, Tool, environment_error, run};
use super::{Facts, file_url, probe};
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::publish::{self, Publication, Staging};
use crate::report::Clip;

/// Most ranges one call may cut.
pub const MAX_RANGES: usize = 8;
/// A WAV file counts its bytes in 32 bits.
const MAX_WAV_BYTES: u64 = u32::MAX as u64;

/// Audio that begins later than its file keeps its place. On other files this
/// filter changes no sample.
pub(super) const KEEP_TIME: &str = "aresample=async=1:first_pts=0";

/// A part of a file, from `start` up to but not including `end`, in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Range {
    pub start: f64,
    pub end: f64,
    /// Absolute path of the new file.
    pub output: PathBuf,
}

/// The files a cut or conversion saved.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
    /// In the order they were asked for.
    pub clips: Vec<Clip>,
    /// What FFmpeg reported about damage in the input. The clips then lack the
    /// audio it could not read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Saves up to [`MAX_RANGES`] parts of `input`, in order.
///
/// Every range and output is checked first. One FFmpeg process then writes all
/// parts, opening the input once per range so it never decodes what lies
/// between them. Nothing is published unless every part is complete.
pub fn cut(input: &Path, ranges: &[Range], cancel: &CancelToken) -> Result<Exported> {
    if ranges.is_empty() || ranges.len() > MAX_RANGES {
        return Err(HearError::invalid(format!(
            "Cut takes 1 to {MAX_RANGES} ranges, got {}",
            ranges.len()
        ))
        .with_hint("Split the ranges over several commands."));
    }
    for range in ranges {
        // FFmpeg counts time in microseconds.
        if range.end - range.start < 0.000_001 {
            return Err(HearError::invalid(format!(
                "The range from {} to {} s has no length",
                range.start, range.end
            ))
            .with_hint("The end must be later than the start."));
        }
    }
    let parts: Vec<Part> = ranges
        .iter()
        .map(|range| Part {
            start: range.start,
            seconds: Some(range.end - range.start),
            output: &range.output,
        })
        .collect();
    export(input, &parts, cancel)
}

/// Saves all of `input` in the format `output` names.
pub fn convert(input: &Path, output: &Path, cancel: &CancelToken) -> Result<Exported> {
    let whole = Part {
        start: 0.0,
        seconds: None,
        output,
    };
    export(input, &[whole], cancel)
}

pub(super) struct Part<'a> {
    start: f64,
    /// `None` for everything after `start`.
    seconds: Option<f64>,
    output: &'a Path,
}

fn export(input: &Path, parts: &[Part], cancel: &CancelToken) -> Result<Exported> {
    super::check_input(input)?;
    let formats = parts
        .iter()
        .map(|part| Format::of(part.output))
        .collect::<Result<Vec<Format>>>()?;
    check_outputs(parts)?;
    let ffmpeg = Tool::ffmpeg()?;
    let facts = Facts::for_formats(&formats)?;

    // One private directory next to each output directory.
    let mut stagings = BTreeMap::new();
    let mut staged = Vec::new();
    for (index, (part, format)) in parts.iter().zip(&formats).enumerate() {
        let dir = part.output.parent().unwrap_or(Path::new(""));
        if !stagings.contains_key(dir) {
            stagings.insert(dir, Staging::create_in(dir)?);
        }
        let name = format!("clip-{}.{}", index + 1, format.extension);
        // Created here so that it is private from the start.
        staged.push(stagings[dir].create_file(&name)?.0);
    }

    let finished = run(command(&ffmpeg, input, parts, &formats, &staged), cancel)?;
    if !finished.status.success() {
        return Err(explain(&finished, input, parts, cancel));
    }
    for ((part, format), staged) in parts.iter().zip(&formats).zip(&staged) {
        let large = fs::metadata(staged).is_ok_and(|metadata| metadata.len() >= MAX_WAV_BYTES);
        if format.is_wav() && large {
            return Err(HearError::new(
                ErrorCode::Unsupported,
                format!(
                    "{} would exceed the 4 GiB limit of WAV",
                    part.output.display()
                ),
            )
            .with_hint("Choose .flac, or cut the file into shorter parts."));
        }
    }
    let mut publications = Vec::new();
    let mut saved = Vec::new();
    for (part, info) in parts.iter().zip(facts.of_all(&staged, &formats, cancel)?) {
        publications.push(Publication {
            staged: info.path.clone(),
            destination: part.output.to_path_buf(),
        });
        saved.push(info.into_clip(part.output, part.start)?);
    }
    if cancel.is_cancelled() {
        return Err(super::tools::interrupted());
    }
    publish::publish(&publications)?;
    // FFmpeg reads on after damage and still succeeds.
    let warning = (!finished.stderr.trim().is_empty()).then(|| {
        format!(
            "Parts of {} may be damaged: {}",
            input.display(),
            finished.complaint()
        )
    });
    Ok(Exported {
        clips: saved,
        warning,
    })
}

fn check_outputs(parts: &[Part]) -> Result<()> {
    let mut seen = HashSet::new();
    for part in parts {
        publish::check_destination(part.output)?;
        // Two spellings of one directory still name one file.
        let dir = part.output.parent().unwrap_or(Path::new(""));
        let dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let mut name = part
            .output
            .file_name()
            .map(OsString::from)
            .unwrap_or_default();
        if cfg!(any(windows, target_os = "macos")) {
            name = name.to_string_lossy().to_lowercase().into();
        }
        if !seen.insert(dir.join(name)) {
            return Err(HearError::invalid(format!(
                "{} is named as the output of two ranges",
                part.output.display()
            ))
            .with_hint("Give every range its own output path.")
            .with_path(part.output));
        }
    }
    Ok(())
}

fn command(
    ffmpeg: &Tool,
    input: &Path,
    parts: &[Part],
    formats: &[Format],
    staged: &[PathBuf],
) -> Command {
    let mut command = ffmpeg.command();
    command.args(["-nostdin", "-v", "error"]);
    command.args(["-abort_on", "empty_output", "-y"]);
    for part in parts {
        command.args(["-protocol_whitelist", "file"]);
        if part.start > 0.0 {
            command.args(["-ss", &micros(part.start)]);
        }
        if let Some(seconds) = part.seconds {
            command.args(["-t", &micros(seconds)]);
        }
        command.arg("-i").arg(file_url(input));
    }
    for (index, ((part, format), staged)) in parts.iter().zip(formats).zip(staged).enumerate() {
        command.args(["-map", &format!("{index}:a:0")]);
        // Tags belong to the file in most formats, to the stream in Ogg.
        command.args(["-map_metadata:g", &format!("{index}:g")]);
        command.args(["-map_metadata:g", &format!("{index}:s:a:0")]);
        command.args(["-map_chapters", "-1"]);
        command.args(["-af", KEEP_TIME]);
        if let Some(seconds) = part.seconds {
            command.args(["-t", &micros(seconds)]);
        }
        format.apply(&mut command);
        command.arg(file_url(staged));
    }
    command
}

fn micros(seconds: f64) -> String {
    format!("{seconds:.6}")
}

/// Finds out why FFmpeg failed. Only failures pay for this extra look.
pub(super) fn explain(
    finished: &Finished,
    input: &Path,
    parts: &[Part],
    cancel: &CancelToken,
) -> HearError {
    if let Some(error) = environment_error(finished) {
        return error;
    }
    match Tool::ffprobe().and_then(|ffprobe| probe::probe(&ffprobe, input, cancel)) {
        Ok(info) => {
            let late = parts
                .iter()
                .find(|part| info.seconds.is_some_and(|seconds| part.start >= seconds));
            if let Some((part, seconds)) = late.zip(info.seconds) {
                return HearError::invalid(format!(
                    "The range starting at {} s lies after the end of {} at {seconds:.3} s",
                    part.start,
                    input.display()
                ))
                .with_hint("Run `hear info` on the file to see its length.")
                .with_path(input);
            }
        }
        // The input itself is the problem.
        Err(error) if error.code != ErrorCode::MissingDependency => return error,
        Err(_) => {}
    }
    if finished.stderr.contains("Output file is empty") {
        return HearError::invalid(format!("{} has no audio there", input.display()))
            .with_hint("Run `hear info` on the file to see its length.")
            .with_path(input);
    }
    HearError::new(
        ErrorCode::BrokenSource,
        format!(
            "FFmpeg could not process {}: {}",
            input.display(),
            finished.complaint()
        ),
    )
    .with_hint("Check that the file is complete, or choose another output format.")
    .with_path(input)
}
