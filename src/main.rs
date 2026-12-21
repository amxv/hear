use std::process::ExitCode;

fn main() -> ExitCode {
    hear::run(std::env::args_os())
}
