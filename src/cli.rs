//! The `clap` parser model and help surface.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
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
  hear record 30 take.wav   Record 30 seconds to take.wav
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
}

#[derive(Debug, Args)]
#[command(after_help = "\
Without OUTPUT, recordings are private WAV files in the temporary directory
that stay until you remove them. Recordings longer than 9 minutes (4.5 minutes
in stereo) are split into consecutive files. An OUTPUT path always gets one
file, and an existing file is never replaced.

Examples:
  hear record                      Record 10 seconds
  hear record 1:30 take.wav        Record 90 seconds to take.wav
  hear record 8 --stereo --json    Keep both channels, print one JSON object
  hear 3 --events                  Print a ready event before recording starts

Exit status: 0 success, 1 failure, 2 usage, 130 interrupted.")]
pub struct RecordArgs {
    /// Length in seconds or [HH:]MM:SS, from 0.01 to 1200.
    #[arg(value_name = "DURATION", default_value = "10", value_parser = time::parse_duration)]
    pub duration: f64,

    /// WAV file to create.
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
    /// Record one output device by its identifier (not supported yet).
    #[arg(long, value_name = "ID")]
    pub device: Option<String>,

    /// Record one application by name (not supported yet).
    #[arg(long, value_name = "NAME")]
    pub app: Option<String>,

    /// Record one application by process ID (not supported yet).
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
pub fn usage_error(error: &clap::Error) -> HearError {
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
    HearError::invalid(message).with_hint("Run `hear --help` or `hear record --help`.")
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
    use clap::CommandFactory;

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
