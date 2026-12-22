//! The endpoint on Linux and macOS: a socket in a directory only its owner can
//! enter. The system tells who is at the other end of a connection.

use std::fs::{self, DirBuilder, File, Permissions};
use std::io::{self, ErrorKind};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use hear_core::{ErrorCode, HearError, Result};
use interprocess::local_socket::{GenericFilePath, Listener, ListenerOptions, Stream, prelude::*};
use rustix::process::geteuid;

const SOCKET: &str = "watch.sock";

/// The directory of this user's watch. It must be the same in every terminal,
/// so it does not depend on where temporary files go.
#[cfg(target_os = "macos")]
pub fn directory() -> Result<PathBuf> {
    std::env::home_dir()
        .filter(|home| home.is_absolute())
        .map(|home| home.join("Library/Application Support/hear"))
        .ok_or_else(|| {
            HearError::new(ErrorCode::Unsupported, "This user has no home directory")
                .with_hint("Set HOME to a directory only you can change.")
        })
}

/// The runtime directory, where PipeWire has its socket too.
#[cfg(not(target_os = "macos"))]
pub fn directory() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", geteuid().as_raw())));
    if base.is_dir() {
        return Ok(base.join("hear"));
    }
    Err(HearError::new(
        ErrorCode::Unsupported,
        format!("The runtime directory {} is not available", base.display()),
    )
    .with_hint("Set XDG_RUNTIME_DIR to a directory only you can access."))
}

pub fn make_private(dir: &Path) -> Result<()> {
    let made = DirBuilder::new().recursive(true).mode(0o700).create(dir);
    made.map_err(|error| {
        HearError::io(format_args!("Cannot create {}", dir.display()), &error).with_path(dir)
    })?;
    is_private(dir).map(|_| ())
}

/// Whether the directory exists. One that others could change is an error.
pub fn is_private(dir: &Path) -> Result<bool> {
    let metadata = match fs::symlink_metadata(dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(
                HearError::io(format_args!("Cannot read {}", dir.display()), &error).with_path(dir),
            );
        }
    };
    if metadata.is_dir() && metadata.uid() == geteuid().as_raw() && metadata.mode() & 0o077 == 0 {
        return Ok(true);
    }
    Err(HearError::new(
        ErrorCode::AccessDenied,
        format!("{} is not a private directory of this user", dir.display()),
    )
    .with_hint("Remove it, or make it yours alone with mode 700.")
    .with_path(dir))
}

/// The socket file as it was created.
pub struct Address {
    path: PathBuf,
    id: Option<(u64, u64)>,
}

impl Address {
    pub fn is_present(&self) -> bool {
        self.id.is_some() && self.id == id(fs::symlink_metadata(&self.path))
    }

    pub fn remove(&self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn listen(dir: &Path) -> io::Result<(Listener, Address)> {
    let path = dir.join(SOCKET);
    match fs::remove_file(&path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let name = path.as_path().to_fs_name::<GenericFilePath>()?;
    // Removing the file is up to the owner, who knows whether it is still its.
    let options = ListenerOptions::new().name(name).reclaim_name(false);
    let listener = options.create_sync()?;
    fs::set_permissions(&path, Permissions::from_mode(0o600))?;
    let id = id(fs::symlink_metadata(&path));
    Ok((listener, Address { path, id }))
}

pub fn connect(dir: &Path) -> io::Result<Stream> {
    let path = dir.join(SOCKET);
    Stream::connect(path.as_path().to_fs_name::<GenericFilePath>()?)
}

pub fn is_same_user(stream: &Stream) -> bool {
    let user = stream.peer_creds().ok().and_then(|peer| peer.euid());
    user == Some(geteuid().as_raw())
}

/// Ends a connection in both directions, also for threads waiting on it. What
/// was written before still arrives.
pub fn hang_up(stream: &Stream) {
    let Stream::UdSocket(socket) = stream;
    let _ = socket.inner().shutdown(Shutdown::Both);
}

pub fn is_same_file(path: &Path, file: &File) -> bool {
    let open = id(file.metadata());
    open.is_some() && open == id(fs::symlink_metadata(path))
}

fn id(metadata: io::Result<fs::Metadata>) -> Option<(u64, u64)> {
    metadata
        .ok()
        .map(|metadata| (metadata.dev(), metadata.ino()))
}
