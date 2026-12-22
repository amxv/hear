//! The `clap` parser model and help surface.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use clap::error::ErrorKind;
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use hear_core::live::DEFAULT_WAIT_SECONDS;
use hear_core::{HearError, TargetSelector, Threshold, time};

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
  hear wait --app Music     Wait until an application makes a sound
  hear watch                Keep the last minute, to save with `hear last 15`
  hear now                  Show what a media player is playing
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
    /// Wait until sound begins.
    Wait(WaitArgs),
    /// Check that there is sound, or that nothing clips.
    Assert(AssertArgs),
    /// Print levels while sound plays.
    Monitor(MonitorArgs),
    /// Write raw samples to a pipe.
    Stream(StreamArgs),
    /// Keep the last minute of sound in memory until stopped.
    Watch(WatchArgs),
    /// Save the most recent sound of a running watch.
    Last(LastArgs),
    /// Show whether a watch is running and what it holds.
    Status(ListArgs),
    /// End a running watch.
    Stop(ListArgs),
    /// List the outputs that can be recorded.
    Devices(ListArgs),
    /// List the applications that use audio.
    Apps(ListArgs),
    /// Show the track and position of open media players.
    Now(NowArgs),
    /// Show the length, format, size and tags of a file.
    Info(InfoArgs),
    /// Save up to eight parts of a file.
    Cut(CutArgs),
    /// Save a file in another format.
    Convert(ConvertArgs),
}

#[derive(Debug, Args)]
#[command(
    override_usage = "hear record [OPTIONS] [DURATION] [OUTPUT]\n       \
hear record [OPTIONS] --until-silence <SECONDS> [OUTPUT]",
    after_help = "\
Without OUTPUT, recordings are private WAV files in the temporary directory
that stay until you remove them. Recordings longer than 9 minutes (4.5 minutes
in stereo) are split into consecutive files.

An OUTPUT path always gets one file, and an existing file is never replaced.
Its extension chooses the format: wav, mp3, m4a, aac, flac, ogg, opus, webm or
aiff. Every format but wav needs FFmpeg.

With --until-silence, the recording starts 250 ms before a sound and ends once
it has been quiet for that long. Nothing is saved if --timeout passes first.

With --app or --pid, only that application and its child processes are
recorded. It may be silent at first, and its exit ends the recording with an
error.

Examples:
  hear record                      Record 10 seconds
  hear record 1:30 take.wav        Record 90 seconds to take.wav
  hear record 8 --stereo --json    Keep both channels, print one JSON object
  hear 3 --events                  Print a ready event before recording starts
  hear 5 --app Music               Record only what Music plays
  hear record --until-silence 3s   Record one sound, however long it is

Exit status: 0 success, 1 failure, 2 usage, 130 interrupted."
)]
pub struct RecordArgs {
    /// Length in seconds or [HH:]MM:SS, from 0.01 to 1200 [default: 10].
    // With --until-silence this is the output, so `take` reads both.
    #[arg(value_name = "DURATION")]
    first: Option<OsString>,

    /// File to create. Its extension chooses the format.
    #[arg(value_name = "OUTPUT")]
    second: Option<PathBuf>,

    /// Start with a sound and stop after this many seconds of silence.
    #[arg(long, value_name = "SECONDS", value_parser = time::parse_duration)]
    pub until_silence: Option<f64>,

    /// Give up if the silence has not ended the recording by then.
    #[arg(long, value_name = "SECONDS", value_parser = time::parse_duration,
        default_value_t = DEFAULT_WAIT_SECONDS, requires = "until_silence")]
    pub timeout: f64,

    /// Level above which sound begins. Silence is 5 dB below it.
    #[arg(long, value_name = "DBFS", value_parser = threshold, allow_negative_numbers = true,
        default_value = "-50", requires = "until_silence")]
    pub threshold_db: Threshold,

    /// Keep two channels instead of mixing down to mono.
    #[arg(long)]
    pub stereo: bool,

    #[command(flatten)]
    pub format: FormatArgs,

    #[command(flatten)]
    pub target: TargetArgs,
}

impl RecordArgs {
    /// The fixed length, unless silence ends the recording, and the output.
    pub fn take(&self) -> hear_core::Result<(Option<f64>, Option<PathBuf>)> {
        let Some(first) = &self.first else {
            let seconds = self.until_silence.is_none().then_some(10.0);
            return Ok((seconds, None));
        };
        if self.until_silence.is_none() {
            let seconds = time::parse_duration(&first.to_string_lossy())?;
            return Ok((Some(seconds), self.second.clone()));
        }
        if self.second.is_some() {
            return Err(HearError::invalid(
                "A recording until silence takes no DURATION, only an OUTPUT",
            ));
        }
        Ok((None, Some(first.into())))
    }
}

#[derive(Debug, Args)]
#[command(after_help = "\
Prints when the sound began, in seconds since the source was armed. Nothing is
saved. If no sound begins before the timeout, that is a failure.

Sound is any channel above the threshold for 40 ms. Playback started after the
ready event of --events is always heard.

Examples:
  hear wait --sound --timeout 60
  hear wait --app Music --events

Exit status: 0 sound began, 1 failure, 2 usage, 130 interrupted.")]
pub struct WaitArgs {
    /// Wait for a sound. There is nothing else to wait for yet.
    #[arg(long)]
    pub sound: bool,

    /// Longest time to wait, from 0.1 to 1200 seconds.
    #[arg(long, value_name = "SECONDS", value_parser = time::parse_duration, default_value_t = DEFAULT_WAIT_SECONDS)]
    pub timeout: f64,

    /// Level above which sound begins.
    #[arg(long, value_name = "DBFS", value_parser = threshold, allow_negative_numbers = true, default_value = "-50")]
    pub threshold_db: Threshold,

    #[command(flatten)]
    pub format: FormatArgs,

    #[command(flatten)]
    pub target: TargetArgs,
}

#[derive(Debug, Args)]
#[command(
    group = clap::ArgGroup::new("claim").required(true),
    override_usage = "hear assert [OPTIONS] <--audible|--no-clipping> [FILE]",
    after_help = "\
With FILE the whole file is tested, which needs FFmpeg. Without it, hear listens
to live sound until the answer is certain, for at most the time of --within.

The result is printed either way. A source that is lost, a damaged file and
anything else that prevents a certain answer is a failure, not a result.

Clipping means three samples in a row at full scale in one channel. That is a
sign of distortion. It does not find every kind.

Examples:
  hear assert --audible --within 5s --app Game --events
  hear assert take.wav --no-clipping --json

Exit status: 0 true, 3 false, 1 failure, 2 usage, 130 interrupted."
)]
pub struct AssertArgs {
    /// Audio or video file to test instead of live sound.
    #[arg(value_name = "FILE", conflicts_with_all = ["within", "device", "app", "pid", "events"])]
    pub input: Option<PathBuf>,

    /// There is sound in any channel.
    #[arg(long, group = "claim")]
    pub audible: bool,

    /// No channel clips.
    #[arg(long, group = "claim")]
    pub no_clipping: bool,

    /// How long to listen at most, from 0.1 to 1200 seconds.
    #[arg(long, value_name = "SECONDS", value_parser = time::parse_duration, default_value = "5")]
    pub within: f64,

    /// Level above which there is sound.
    #[arg(long, value_name = "DBFS", value_parser = threshold, allow_negative_numbers = true,
        default_value = "-50", conflicts_with = "no_clipping")]
    pub threshold_db: Threshold,

    #[command(flatten)]
    pub format: FormatArgs,

    #[command(flatten)]
    pub target: TargetArgs,
}

#[derive(Debug, Args)]
#[command(after_help = "\
Runs until Ctrl-C, or until the program that reads its output closes it. Prints
the peak and RMS level of every channel in dBFS, at most four times per second
and only when something changes, or every 5 seconds. Lost audio is reported, and
a reader that falls behind misses the oldest levels.

With --json, every line is an event: ready, then level, sound, quiet and loss,
and error at the end.

Examples:
  hear monitor
  hear monitor --app Music --json

Exit status: 0 reader closed, 1 failure, 2 usage, 130 interrupted.")]
pub struct MonitorArgs {
    /// Print JSON events, one per line.
    #[arg(long)]
    pub json: bool,

    /// Level above which sound begins. Quiet is 5 dB below it.
    #[arg(long, value_name = "DBFS", value_parser = threshold, allow_negative_numbers = true, default_value = "-50")]
    pub threshold_db: Threshold,

    #[command(flatten)]
    pub target: TargetArgs,
}

#[derive(Debug, Args)]
#[command(after_help = "\
Writes 48000 Hz stereo as interleaved little-endian 32-bit floats: 8 bytes per
frame, without a header. A mono source is on both channels. The first bytes
arrive once the source is armed, and silence is sent as zeros.

Ends when the reader closes the pipe or with Ctrl-C. Lost audio ends it with an
error, and so does a reader that takes nothing for 5 seconds.

Examples:
  hear stream | my-analyzer
  hear stream --app Music | ffplay -f f32le -ar 48000 -ch_layout stereo -

Exit status: 0 reader closed, 1 failure, 2 usage, 130 interrupted.")]
pub struct StreamArgs {
    /// Sample format.
    #[arg(long, value_enum, default_value_t = PcmFormat::F32le)]
    pub format: PcmFormat,

    #[command(flatten)]
    pub target: TargetArgs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PcmFormat {
    /// 32-bit float, little-endian
    F32le,
}

#[derive(Debug, Args)]
#[command(after_help = "\
Runs until Ctrl-C or `hear stop`. With --events it also ends when the program
that reads them closes the pipe or exits, so a crash leaves no recorder behind.
To keep a watch for longer than that, start it without --events and look after it
with `hear status`.

Meanwhile `hear last` saves what was just heard and `hear status` shows how
much there is. Only you can reach your watch, and you can run one at a time.

The sound stays in memory and is gone when the watch ends. Nothing is written to
disk until you save it. Lost audio also discards what came before it.

Examples:
  hear watch                       Keep the last 60 seconds
  hear watch --buffer 5:00 --app Music
  hear last 15 --json              Save the last 15 of them

Exit status: 0 stopped with `hear stop` or reader closed, 1 failure, 2 usage, 130
interrupted.")]
pub struct WatchArgs {
    /// How much to keep, from 1 to 300 seconds.
    #[arg(long, value_name = "SECONDS", value_parser = time::parse_duration, default_value = "60")]
    pub buffer: f64,

    #[command(flatten)]
    pub format: FormatArgs,

    #[command(flatten)]
    pub target: TargetArgs,
}

#[derive(Debug, Args)]
#[command(after_help = "\
Saves sound that has already played, up to the moment you run this. It needs a
running `hear watch`, which goes on. If the watch does not hold that much, the
error says how much it has and nothing is saved.

Without OUTPUT, the recording is a private WAV file in the temporary directory
that stays until you remove it. The extension of OUTPUT chooses the format.
Every format but wav needs FFmpeg, and an existing file is never replaced.

Examples:
  hear last 15
  hear last 30s chime.mp3 --stereo

Exit status: 0 success, 1 failure, 2 usage, 130 interrupted.")]
pub struct LastArgs {
    /// How much to save in seconds or MM:SS, from 0.01 to 300.
    #[arg(value_name = "DURATION", value_parser = time::parse_duration)]
    pub seconds: f64,

    /// File to create. Its extension chooses the format.
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Keep two channels instead of mixing down to mono.
    #[arg(long)]
    pub stereo: bool,

    /// Print one JSON object when done.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Print one JSON object.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(after_help = "\
Asks every open player and prints its state, track and position. Nothing is
recorded, started or downloaded, and no other command asks a player. This takes at
most 5 seconds. A player tells what it is playing, not whether you can hear it.

On a Mac only Spotify and Music can be asked, and macOS asks you once for each
whether your terminal may control it. On Windows these are the players shown in
the media controls, and on Linux those that support MPRIS.

The current player comes first: the only one that is playing, or if none is, the
only one that is paused. With --json it has \"current\": true. If several play at
once, none has, and the choice is yours.

No open player is a success with an empty list. If a player does not answer and no
other one is playing, hear does not know, which is a failure.

Exit status: 0 success, 1 failure, 2 usage, 130 interrupted.")]
pub struct NowArgs {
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

    /// Print JSON events, one per line: ready first, complete or error last.
    #[arg(long)]
    pub events: bool,
}

/// What a live command listens to. The default output when none is given.
#[derive(Debug, Args)]
#[group(multiple = false)]
pub struct TargetArgs {
    /// Listen to this output instead of the default (see `hear devices`).
    #[arg(long, value_name = "ID")]
    pub device: Option<String>,

    /// Listen only to the application with this name (see `hear apps`).
    #[arg(long, value_name = "NAME")]
    pub app: Option<String>,

    /// Listen only to this process and its children.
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

fn threshold(text: &str) -> hear_core::Result<Threshold> {
    let db = text
        .parse()
        .map_err(|_| HearError::invalid(format!("Invalid level {text:?}")))?;
    Threshold::new(db)
}

/// Parses expanded arguments and checks what clap cannot.
pub fn parse(args: &[OsString]) -> Result<Cli, clap::Error> {
    let cli = Cli::try_parse_from(args)?;
    if let Command::Record(record) = &cli.command
        && let Err(error) = record.take()
    {
        let mut command = Cli::command();
        if let Some(record) = command.find_subcommand("record").cloned() {
            command = record;
        }
        return Err(command.error(ErrorKind::ValueValidation, error));
    }
    Ok(cli)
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
