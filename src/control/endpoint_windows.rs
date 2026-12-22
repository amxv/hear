//! The endpoint on Windows: a named pipe that only its owner may open.
//!
//! Any program can create a pipe with a name that is free, so a client must not
//! trust a fixed one. The name is random, and the owner leaves it in a file in
//! the user's local application data, which other users cannot write. The pipe
//! disappears with its owner. The access list is checked by the system when a
//! client connects, and network clients are refused.

use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use hear_core::publish::random_id;
use hear_core::{ErrorCode, HearError, Result};
use interprocess::local_socket::{GenericFilePath, Listener, ListenerOptions, Stream, prelude::*};
use interprocess::os::windows::local_socket::ListenerOptionsExt;
use interprocess::os::windows::security_descriptor::SecurityDescriptor;
use widestring::U16CString;

const NAME: &str = "watch.pipe";
/// Full access for the owner of the pipe, inherited from nowhere, and none for
/// anybody else.
const OWNER_ONLY: &str = "D:P(A;;GA;;;OW)";

pub fn directory() -> Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("hear"))
        .ok_or_else(|| {
            HearError::new(ErrorCode::Unsupported, "LOCALAPPDATA is not set")
                .with_hint("Run hear in an ordinary user session.")
        })
}

/// Directories here inherit the access list of the user's profile.
pub fn make_private(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).map_err(|error| {
        HearError::io(format_args!("Cannot create {}", dir.display()), &error).with_path(dir)
    })
}

/// Whether the directory exists.
pub fn is_private(dir: &Path) -> Result<bool> {
    Ok(dir.is_dir())
}

/// The file with the name of the pipe.
pub struct Address {
    path: PathBuf,
    name: String,
}

impl Address {
    pub fn is_present(&self) -> bool {
        fs::read_to_string(&self.path).is_ok_and(|name| name == self.name)
    }

    pub fn remove(&self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn listen(dir: &Path) -> io::Result<(Listener, Address)> {
    let name = format!("hear-{}", random_id());
    let access = U16CString::from_str(OWNER_ONLY).map_err(io::Error::other)?;
    let listener = ListenerOptions::new()
        .name(pipe(&name).to_fs_name::<GenericFilePath>()?)
        .security_descriptor(SecurityDescriptor::deserialize(&access)?)
        .create_sync()?;
    let path = dir.join(NAME);
    fs::write(&path, &name)?;
    Ok((listener, Address { path, name }))
}

pub fn connect(dir: &Path) -> io::Result<Stream> {
    let name = fs::read_to_string(dir.join(NAME))?;
    let id = name.strip_prefix("hear-").unwrap_or_default();
    // Empty while the owner is writing it.
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ErrorKind::NotFound.into());
    }
    Stream::connect(pipe(&name).to_fs_name::<GenericFilePath>()?)
}

fn pipe(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

/// The access list let nobody else in, and a client found the name where only
/// its own user can put one.
pub fn is_same_user(_stream: &Stream) -> bool {
    true
}

/// Pipes cannot be ended from this side while a thread waits on them. The
/// client's exit ends them.
pub fn hang_up(_stream: &Stream) {}

/// Whether the file is still there. Its identity is not available in safe Rust.
pub fn is_same_file(path: &Path, _file: &File) -> bool {
    path.is_file()
}
