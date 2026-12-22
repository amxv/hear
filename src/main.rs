use std::process::ExitCode;

fn main() -> ExitCode {
    hear_core::session::prepare_process();
    #[cfg(unix)]
    hear::launcher::follow();
    hear::run(std::env::args_os())
}
