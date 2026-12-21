//! The `clap` parser model and help surface.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use clap::{Args, CommandFactory, Parser, Subcommand};
use hear_core::{HearError, TargetSelector, time};

#[derive(Debug, Parser)]
#[command(
    version,
    about = env!("CARGO_PKG_DESCRIPTION"),
    override_usage = "hear [SECONDS] [OPTIONS]\n       hear <COMMAND>",
    after_help = "\
Without a command, hear records: `hear` captures the next 10 seconds of
computer sound and `hear 5` the next 5.

Examples:
  hear                      Record 10 seconds and print the file path
  hear 5 --json             Record 5 seconds and print one JSON object
  hear 5 --app Music        Record only what one application plays
  hear record 30 take.mp3   Record 30 seconds to take.mp3
  hear cut mix.flac 1:05 1:12 hook.wav
  hear record --help        Show every recording option"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Record what the computer is playing.
    Record(RecordArgs),
    /// List the outputs that can be recorded.
    Devices(ListArgs),
    /// List the applications that use audio.
    Apps(ListArgs),
    /// Show the length, format, size and tags of a file.
    Info(InfoArgs),
    /// Save up to eight parts of a file.
    Cut(CutArgs),
    /// Save a file in another format.
    Convert(ConvertArgs),
}

#[derive(Debug, Args)]
#[command(after_help = "\
Without OUTPUT, recordings are private WAV files in the temporary directory
that stay until you remove them. Recordings longer than 9 minutes (4.5 minutes
in stereo) are split into consecutive files.

An OUTPUT path always gets one file, and an existing file is never replaced.
Its extension chooses the format: wav, mp3, m4a, aac, flac, ogg, opus, webm or
aiff. Every format but wav needs FFmpeg.

With --app or --pid, only that application and its child processes are
recorded. It may be silent at first, and its exit ends the recording with an
error.

Examples:
  hear record                      Record 10 seconds
  hear record 1:30 take.wav        Record 90 seconds to take.wav
  hear record 8 --stereo --json    Keep both channels, print one JSON object
  hear 3 --events                  Print a ready event before recording starts
  hear 5 --app Music               Record only what Music plays

Exit status: 0 success, 1 failure, 2 usage, 130 interrupted.")]
pub struct RecordArgs {
    /// Length in seconds or [HH:]MM:SS, from 0.01 to 1200.
    #[arg(value_name = "DURATION", default_value = "10", value_parser = time::parse_duration)]
    pub duration: f64,

    /// File to create. Its extension chooses the format.
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Keep two channels instead of mixing down to mono.
    #[arg(long)]
    pub stereo: bool,

    #[command(flatten)]
    pub format: FormatArgs,

    #[command(flatten)]
    pub target: TargetArgs,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Print one JSON object.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(after_help = "\
Needs ffprobe, which comes with FFmpeg.

Example:
  hear info \"My song.flac\" --json")]
pub struct InfoArgs {
    /// Audio or video file to describe.
    #[arg(value_name = "FILE")]
    pub input: PathBuf,

    /// Print one JSON object.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(
    override_usage = "hear cut [OPTIONS] <FILE> <START> <END> [OUTPUT]\n       \
hear cut [OPTIONS] <FILE> <START> <END> <OUTPUT> <START> <END> <OUTPUT>...",
    after_help = "\
Times are seconds or [HH:]MM:SS with decimals. A part that reaches past the end
of the file is shorter. Without OUTPUT, the part becomes a private WAV file in
the temporary directory. The extension of OUTPUT chooses the format: wav, mp3,
m4a, aac, flac, ogg, opus, webm or aiff. Existing files are never replaced, and
if one part fails, none is saved.

Several parts in one command are faster than one command for each. Needs
FFmpeg.

Examples:
  hear cut mix.flac 1:05 1:12.5
  hear cut mix.flac 1:05 1:12.5 hook.mp3
  hear cut mix.flac 0 2 a.wav 1:05 1:07 b.wav 3:20 3:22 c.wav --json"
)]
pub struct CutArgs {
    /// Audio or video file to cut from.
    #[arg(value_name = "FILE")]
    pub input: PathBuf,

    /// Start and end time, and the file to create.
    #[arg(value_name = "START END OUTPUT", required = true, num_args = 1..)]
    pub ranges: Vec<OsString>,

    /// Print one JSON object when done.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(after_help = "\
The extension of OUTPUT chooses the format: wav, mp3, m4a, aac, flac, ogg, opus,
webm or aiff. An existing file is never replaced. Needs FFmpeg.

Example:
  hear convert take.wav take.mp3")]
pub struct ConvertArgs {
    /// Audio or video file to convert.
    #[arg(value_name = "FILE")]
    pub input: PathBuf,

    /// File to create.
    #[arg(value_name = "OUTPUT")]
    pub output: PathBuf,

    /// Print one JSON object when done.
    #[arg(long)]
    pub json: bool,
}

/// How a live command reports its result.
#[derive(Debug, Args)]
pub struct FormatArgs {
    /// Print one JSON object when done.
    #[arg(long, conflicts_with = "events")]
    pub json: bool,

    /// Print JSON events, one per line: ready, then complete or error.
    #[arg(long)]
    pub events: bool,
}

/// What a live command listens to. The default output when none is given.
#[derive(Debug, Args)]
#[group(multiple = false)]
pub struct TargetArgs {
    /// Record this output instead of the default (see `hear devices`).
    #[arg(long, value_name = "ID")]
    pub device: Option<String>,

    /// Record only the application with this name (see `hear apps`).
    #[arg(long, value_name = "NAME")]
    pub app: Option<String>,

    /// Record only this process and its children.
    #[arg(long, value_name = "PID")]
    pub pid: Option<u32>,
}

impl TargetArgs {
    pub fn selector(&self) -> TargetSelector {
        if let Some(id) = &self.device {
            TargetSelector::Device(id.clone())
        } else if let Some(name) = &self.app {
            TargetSelector::Application(name.clone())
        } else if let Some(pid) = self.pid {
            TargetSelector::Pid(pid)
        } else {
            TargetSelector::DefaultOutput
        }
    }
}

/// Turns the bare and numeric forms into the `record` command, so `hear`,
/// `hear 5` and `hear --json 5` parse exactly like their long forms.
pub fn expand_shorthand(mut args: Vec<OsString>) -> Vec<OsString> {
    if args.is_empty() {
        args.push("hear".into());
    }
    let shorthand = match args.get(1).and_then(|arg| arg.to_str()) {
        None => args.len() == 1,
        Some("-h" | "--help" | "-V" | "--version") => false,
        Some(arg) => arg.starts_with(|c: char| c == '-' || c == '.' || c.is_ascii_digit()),
    };
    if shorthand {
        args.insert(1, "record".into());
    }
    args
}

/// Converts a clap failure to the shared error value.
pub fn usage_error(args: &[OsString], error: &clap::Error) -> HearError {
    let text = error.render().to_string();
    let message = text
        .split("\n\n")
        .next()
        .unwrap_or_default()
        .trim()
        .trim_start_matches("error: ")
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ");
    let command = args
        .get(1)
        .and_then(|arg| arg.to_str())
        .filter(|name| Cli::command().find_subcommand(name).is_some());
    HearError::invalid(message).with_hint(match command {
        Some(name) => format!("Run `hear {name} --help`."),
        None => "Run `hear --help`.".to_owned(),
    })
}

/// Whether `flag` was given before any `--` separator.
pub fn has_flag(args: &[OsString], flag: &str) -> bool {
    args.iter()
        .skip(1)
        .take_while(|arg| arg.as_os_str() != OsStr::new("--"))
        .any(|arg| arg.as_os_str() == OsStr::new(flag))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(args: &[&str]) -> Vec<String> {
        expand_shorthand(args.iter().map(OsString::from).collect())
            .into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect()
    }

    #[test]
    fn parser_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn shorthand_becomes_record() {
        assert_eq!(expand(&["hear"]), ["hear", "record"]);
        assert_eq!(expand(&["hear", "5"]), ["hear", "record", "5"]);
        assert_eq!(
            expand(&["hear", "--json", "5"]),
            ["hear", "record", "--json", "5"]
        );
        for args in [
            ["hear", "record"],
            ["hear", "--help"],
            ["hear", "-V"],
            ["hear", "nope"],
        ] {
            assert_eq!(expand(&args), args);
        }
    }
}
