//! Notices that the program reading standard output is gone, also while there is
//! nothing to write.

use std::fs::File;

use hear_core::{CancelToken, HearError, Result};

/// Sets `gone` and then `cancel` once nobody can read `output` any more. A file
/// or a terminal that stays open never does that. The thread ends with the
/// process.
pub fn watch(output: File, gone: CancelToken, cancel: CancelToken) -> Result<()> {
    std::thread::Builder::new()
        .name("hear-reader".to_owned())
        .spawn(move || {
            if wait(output) {
                gone.cancel();
                cancel.cancel();
            }
        })
        .map(|_| ())
        .map_err(|error| HearError::io("Cannot start a thread", &error))
}

/// Sleeps until the system reports the hangup. False if it cannot tell.
#[cfg(unix)]
fn wait(output: File) -> bool {
    use rustix::event::{PollFd, PollFlags, poll};
    use rustix::io::Errno;

    loop {
        // Linux always reports a hangup. macOS does if it is asked for.
        let mut states = [PollFd::new(&output, PollFlags::HUP)];
        match poll(&mut states, None) {
            Ok(_) => {
                return states[0]
                    .revents()
                    .intersects(PollFlags::HUP | PollFlags::ERR);
            }
            Err(Errno::INTR) => {}
            Err(_) => return false,
        }
    }
}

/// Safe Rust can only ask a Windows pipe by writing to it, and writing nothing
/// looks like the end to some readers. A space before the next line of JSON
/// belongs to that line and changes nothing.
#[cfg(windows)]
fn wait(mut output: File) -> bool {
    use std::io::{IsTerminal, Write};

    // The spaces would be visible there.
    if output.is_terminal() {
        return false;
    }
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if output.write_all(b" ").is_err() {
            return true;
        }
    }
}
