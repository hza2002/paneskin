//! Per-user local terminal scratch space for image leases and pack snapshots.
use rustix::fs::{CWD, Mode, OFlags, mkdirat, openat};
use rustix::io::Errno;
use rustix::process::geteuid;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub(crate) fn for_user() -> io::Result<(PathBuf, File)> {
    // Live sessions must coordinate across different TMPDIR values. Unit
    // tests use their harness's scratch directory to avoid taking live leases.
    #[cfg(not(test))]
    let base = Path::new(if cfg!(target_os = "macos") {
        "/private/tmp"
    } else {
        "/tmp"
    });
    #[cfg(test)]
    let base = std::env::temp_dir();
    let path = base.join(format!("paneskin-graphics-{}", geteuid().as_raw()));
    let directory = open_private(&path)?;
    Ok((path, directory))
}

pub(crate) fn open_private(path: &Path) -> io::Result<File> {
    open_private_at(CWD, path)
}

pub(crate) fn open_private_at(parent: impl AsFd, path: &Path) -> io::Result<File> {
    if let Err(error) = mkdirat(&parent, path, Mode::RWXU)
        && error != Errno::EXIST
    {
        return Err(error.into());
    }
    let dir = File::from(openat(
        &parent,
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let metadata = dir.metadata()?;
    if metadata.uid() != geteuid().as_raw() || metadata.mode() & 0o777 != 0o700 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}
