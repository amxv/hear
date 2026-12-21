//! The `hear` command: argument parsing, dispatch and rendering around
//! [`hear_core`].

pub mod cli;
pub mod commands;
pub mod output;

use std::ffi::OsString;
use std::process::ExitCode;

use clap::Parser;
use clap::error::ErrorKind;

use cli::{Cli, Command};
use output::Output;

/// Runs one invocation and returns its exit status.
///
/// Statuses are 0 for success, 1 for a runtime failure, 2 for usage, 3 for a
/// completed negative assertion and 130 for an interrupt.
pub fn run(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = cli::expand_shorthand(args.into_iter().collect());
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(error) => return usage(&args, &error),
    };
    match cli.command {
        Command::Record(args) => {
            let output = Output::new(args.format.json, args.format.events);
            finish(&output, commands::record::run(&args, &output))
        }
    }
}

fn finish(output: &Output, result: hear_core::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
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
    finish(&output, Err(cli::usage_error(error)))
}
