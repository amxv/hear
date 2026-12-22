//! The `hear` command: argument parsing, dispatch and rendering around
//! [`hear_core`].

pub mod cli;
pub mod commands;
pub mod control;
pub mod events;
pub mod hangup;
#[cfg(unix)]
pub mod launcher;
pub mod output;
pub mod text;

use std::ffi::OsString;
use std::process::ExitCode;

use clap::error::ErrorKind;

use cli::Command;
use hear_core::ErrorCode;
use output::Output;

/// Runs one invocation and returns its exit status.
///
/// Statuses are 0 for success, 1 for a runtime failure, 2 for usage, 3 for a
/// completed negative assertion and 130 for an interrupt.
pub fn run(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = cli::expand_shorthand(args.into_iter().collect());
    let cli = match cli::parse(&args) {
        Ok(cli) => cli,
        Err(error) => return usage(&args, &error),
    };
    match cli.command {
        Command::Record(args) => {
            let output = Output::new(args.format.json, args.format.events);
            finish(output, commands::record::run(&args, output))
        }
        Command::Wait(args) => {
            let output = Output::new(args.format.json, args.format.events);
            finish(output, commands::listen::wait(&args, output))
        }
        Command::Assert(args) => {
            let output = Output::new(args.format.json, args.format.events);
            finish(output, commands::listen::assert(&args, output))
        }
        Command::Monitor(args) => {
            let output = Output::new(false, args.json);
            finish(output, commands::monitor::run(&args, output))
        }
        Command::Stream(args) => finish(Output::Human, commands::stream::run(&args)),
        Command::Watch(args) => {
            let output = Output::new(args.format.json, args.format.events);
            finish(output, commands::watch::run(&args, output))
        }
        Command::Status(args) => {
            let output = Output::new(args.json, false);
            finish(output, commands::watch::status(output))
        }
        Command::Last(args) => {
            let output = Output::new(args.json, false);
            finish(output, commands::watch::last(&args, output))
        }
        Command::Stop(args) => {
            let output = Output::new(args.json, false);
            finish(output, commands::watch::stop(output))
        }
        Command::Devices(args) => {
            let output = Output::new(args.json, false);
            finish(output, commands::targets::devices(output))
        }
        Command::Apps(args) => {
            let output = Output::new(args.json, false);
            finish(output, commands::targets::applications(output))
        }
        Command::Now(args) => {
            let output = Output::new(args.json, false);
            finish(output, commands::now::run(output))
        }
        Command::Info(args) => {
            let output = Output::new(args.json, false);
            finish(output, commands::media::info(&args, output))
        }
        Command::Cut(args) => {
            let output = Output::new(args.json, false);
            finish(output, commands::media::cut(&args, output))
        }
        Command::Convert(args) => {
            let output = Output::new(args.json, false);
            finish(output, commands::media::convert(&args, output))
        }
    }
}

/// How a command that could do its work ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success,
    /// An assertion was tested and is false. Its verdict is already printed.
    Negative,
    /// The command failed and has already printed why.
    Reported(ErrorCode),
}

fn finish(output: Output, result: hear_core::Result<Outcome>) -> ExitCode {
    match result {
        Ok(Outcome::Success) => ExitCode::SUCCESS,
        Ok(Outcome::Negative) => ExitCode::from(ErrorCode::NegativeVerdict.exit_status()),
        Ok(Outcome::Reported(code)) => ExitCode::from(code.exit_status()),
        Err(error) => {
            output.failure(&error);
            ExitCode::from(error.exit_status())
        }
    }
}

/// Renders a parse failure in the form the caller asked for. Help and version
/// requests arrive here too and always print as text.
fn usage(args: &[OsString], error: &clap::Error) -> ExitCode {
    let output = Output::from_raw_args(args);
    let requested = matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    );
    if requested || output == Output::Human {
        let printed = error.print();
        return if requested && printed.is_ok() {
            ExitCode::SUCCESS
        } else if requested {
            ExitCode::FAILURE
        } else {
            ExitCode::from(2)
        };
    }
    finish(output, Err(cli::usage_error(args, error)))
}
