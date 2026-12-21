//! Private staging and atomic no-replace publication.
//!
//! Outputs are written into a private staging directory created next to the
//! destination (owner-only on Unix), checked, and then published with a hard
//! link, which fails instead of replacing an existing file. The staging
//! directory and every unpublished file are removed when [`Staging`] drops.
//! Publication of several files is ordered, not atomic as a group: if a later
//! link fails, the error names the outputs already committed.

use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::error::{ErrorCode, HearError, Result};

/// A private directory for files that are not yet published.
#[derive(Debug)]
pub struct Staging {
    dir: PathBuf,
}

impl Staging {
    /// Creates a fresh `.hear-*` directory inside `parent`.
    pub fn create_in(parent: &Path) -> Result<Staging> {
        for _ in 0..8 {
            let dir = parent.join(format!(".hear-{}", random_id()));
            match create_private_dir(&dir) {
                Ok(()) => return Ok(Staging { dir }),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(HearError::io(
                        format_args!("Cannot create a staging directory in {}", parent.display()),
                        &error,
                    )
                    .with_path(parent));
                }
            }
        }
        Err(HearError::new(
            ErrorCode::IoError,
            format!(
                "Cannot create a unique staging directory in {}",
                parent.display()
            ),
        ))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Creates a new owner-only file in the staging directory.
    pub fn create_file(&self, name: &str) -> Result<(PathBuf, File)> {
        let path = self.dir.join(name);
        let mut options = OpenOptions::new();
        options.write(true).read(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path).map_err(|error| {
            HearError::io(format_args!("Cannot create {}", path.display()), &error)
        })?;
        Ok((path, file))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(dir)
}

/// Windows directories inherit the access list of their parent, which limits
/// the default temporary directory to its owner.
#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir(dir)
}

/// One staged file and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    pub staged: PathBuf,
    pub destination: PathBuf,
}

/// Publishes every staged file without replacing anything.
///
/// The whole batch is checked first: each staged file must be a non-empty
/// regular file and no destination may exist. Files are then linked in order.
/// A destination created concurrently by someone else is left untouched.
pub fn publish(items: &[Publication]) -> Result<()> {
    for item in items {
        let metadata = fs::metadata(&item.staged).map_err(|error| {
            HearError::io(
                format_args!("Staged output {} is missing", item.staged.display()),
                &error,
            )
        })?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(HearError::new(
                ErrorCode::Internal,
                format!("Staged output {} is empty", item.staged.display()),
            ));
        }
        if fs::symlink_metadata(&item.destination).is_ok() {
            return Err(output_exists(&item.destination));
        }
    }
    let mut committed = Vec::new();
    for item in items {
        if let Err(error) = fs::hard_link(&item.staged, &item.destination) {
            let failure = if error.kind() == ErrorKind::AlreadyExists && committed.is_empty() {
                output_exists(&item.destination)
            } else if committed.is_empty() {
                HearError::io(
                    format_args!("Cannot publish {}", item.destination.display()),
                    &error,
                )
                .with_path(&item.destination)
            } else {
                HearError::new(
                    ErrorCode::IncompletePublication,
                    format!(
                        "Published {} of {} outputs; {} failed: {error}",
                        committed.len(),
                        items.len(),
                        item.destination.display()
                    ),
                )
                .with_hint("The committed outputs are complete. Remove or keep them, then retry.")
                .with_path(&item.destination)
            };
            return Err(failure.with_committed(committed));
        }
        committed.push(item.destination.clone());
    }
    Ok(())
}

/// Checks a named destination before any work starts: it must not exist, and
/// its directory must.
pub fn check_destination(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path).is_ok() {
        return Err(output_exists(path));
    }
    check_directory(path.parent().unwrap_or(Path::new("")))
}

pub(crate) fn check_directory(dir: &Path) -> Result<()> {
    if fs::metadata(dir).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(());
    }
    Err(
        HearError::invalid(format!("Output directory {} does not exist", dir.display()))
            .with_hint("Create the directory first or choose another output path.")
            .with_path(dir),
    )
}

/// The error for a destination that already exists.
pub fn output_exists(path: &Path) -> HearError {
    HearError::new(
        ErrorCode::OutputExists,
        format!("{} already exists", path.display()),
    )
    .with_hint("Choose a new output path. hear never replaces existing files.")
    .with_path(path)
}

/// A random lowercase hexadecimal identifier with 64 bits of entropy.
pub fn random_id() -> String {
    let mut bytes = [0_u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        // Fall back to the clock and process ID; uniqueness is still
        // enforced by create_new and hard_link.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        bytes = ((nanos as u64) ^ (u64::from(std::process::id()) << 32)).to_le_bytes();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_and_cleans_staging() {
        let root = tempfile::tempdir().unwrap();
        let staging = Staging::create_in(root.path()).unwrap();
        let (path, _) = staging.create_file("a.wav").unwrap();
        fs::write(&path, b"data").unwrap();
        let destination = root.path().join("out.wav");
        publish(&[Publication {
            staged: path,
            destination: destination.clone(),
        }])
        .unwrap();
        let staging_dir = staging.dir().to_path_buf();
        drop(staging);
        assert_eq!(fs::read(&destination).unwrap(), b"data");
        assert!(!staging_dir.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&destination).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn refuses_existing_destination_before_linking_any() {
        let root = tempfile::tempdir().unwrap();
        let staging = Staging::create_in(root.path()).unwrap();
        let (a, _) = staging.create_file("a").unwrap();
        let (b, _) = staging.create_file("b").unwrap();
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        fs::write(&second, b"theirs").unwrap();
        let error = publish(&[
            Publication {
                staged: a,
                destination: first.clone(),
            },
            Publication {
                staged: b,
                destination: second.clone(),
            },
        ])
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::OutputExists);
        assert!(!first.exists());
        assert_eq!(fs::read(&second).unwrap(), b"theirs");
    }

    #[test]
    fn late_race_reports_committed_outputs() {
        let root = tempfile::tempdir().unwrap();
        let staging = Staging::create_in(root.path()).unwrap();
        let (a, _) = staging.create_file("a").unwrap();
        fs::write(&a, b"a").unwrap();
        let first = root.path().join("first");
        // The same destination twice simulates a concurrent creator winning
        // the second link after the first succeeded.
        let error = publish(&[
            Publication {
                staged: a.clone(),
                destination: first.clone(),
            },
            Publication {
                staged: a,
                destination: first.clone(),
            },
        ])
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::IncompletePublication);
        assert_eq!(error.committed, vec![first.clone()]);
        assert_eq!(fs::read(&first).unwrap(), b"a");
    }
}
