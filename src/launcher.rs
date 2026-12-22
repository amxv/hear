//! Ends hear together with the npm launcher that started it.
//!
//! The npm package runs hear through a small Node program that waits for it but
//! passes on no signal. A program that stops `hear` therefore stops only the
//! launcher, and the recording would go on where nobody sees it.
//!
//! There is no such module on Windows: safe Rust cannot ask it for the parent of a
//! process.

use std::path::Path;
use std::time::Duration;

use rustix::process::{Signal, getpid, getppid, kill_process};

/// Where the npm package keeps the binary. Nothing else starts it from there.
const PACKAGE_DIRECTORY: &str = ".bin_real";

/// Whether this is the binary inside the npm package.
fn is_packaged(program: &Path) -> bool {
    program
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == PACKAGE_DIRECTORY)
}

/// Lets hear end as if it had been told to when its launcher is gone. Does
/// nothing without one. The thread ends with the process.
pub fn follow() {
    if !std::env::current_exe().is_ok_and(|program| is_packaged(&program)) {
        return;
    }
    let launcher = getppid();
    // Without the thread hear works as it does everywhere else.
    let _ = std::thread::Builder::new()
        .name("hear-launcher".to_owned())
        .spawn(move || {
            while getppid() == launcher {
                std::thread::sleep(Duration::from_millis(250));
            }
            let _ = kill_process(getpid(), Signal::TERM);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_binary_of_the_npm_package_has_a_launcher() {
        let package = "/lib/node_modules/@amxv/hear/node_modules/.bin_real/hear";
        assert!(is_packaged(Path::new(package)));
        assert!(!is_packaged(Path::new("/usr/local/bin/hear")));
    }
}
