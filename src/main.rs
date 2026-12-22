use std::process::ExitCode;

fn main() -> ExitCode {
    hear_core::session::prepare_process();
    hear::run(std::env::args_os())
}
