//! Private copy-on-write packs for verified local terminal receivers.

use rustix::fs::{
    AtFlags, CloneFlags, Dir, FileType, Mode, OFlags, fclonefileat, openat, statat, unlinkat,
};
use rustix::io::Errno;
use rustix::process::{Pid, geteuid, getpid, test_kill_process};
use std::fs::File;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

const SCAN_LIMIT: usize = 128;
const NONCE_LENGTH: usize = 12;

pub(super) struct Snapshot {
    path: Arc<Path>,
    _name: tempfile::TempPath,
}

impl Snapshot {
    pub(super) fn path(&self) -> Arc<Path> {
        Arc::clone(&self.path)
    }
}

pub(super) fn create(source: &File) -> io::Result<(File, Snapshot)> {
    let (base, base_directory) = crate::graphics_directory::for_user()?;
    // Use a dedicated directory so the scan budget stays independent of the
    // persistent image ID lease shards.
    let leaf = Path::new("snapshots");
    let directory = crate::graphics_directory::open_private_at(&base_directory, leaf)?;
    create_in(source, &base.join(leaf), &directory)
}

fn create_in(source: &File, parent: &Path, directory: &File) -> io::Result<(File, Snapshot)> {
    prune_dead_snapshots(directory);

    let name = tempfile::Builder::new()
        .prefix(&format!("frames-{}-", getpid().as_raw_nonzero()))
        .rand_bytes(NONCE_LENGTH)
        .make_in(parent, |path| {
            let leaf = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            fclonefileat(source, directory, leaf, CloneFlags::NOOWNERCOPY)?;
            Ok(())
        })?
        .into_temp_path();
    let file = File::from(openat(
        directory,
        name.file_name().ok_or(io::ErrorKind::InvalidInput)?,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
        Mode::empty(),
    )?);
    file.set_permissions(std::fs::Permissions::from_mode(0o400))?;
    let snapshot = Snapshot {
        path: Arc::from(name.to_path_buf().into_boxed_path()),
        _name: name,
    };
    Ok((file, snapshot))
}

fn snapshot_owner(name: &str) -> Option<Pid> {
    let (pid, nonce) = name.strip_prefix("frames-")?.split_once('-')?;
    if pid.starts_with('0')
        || !pid.bytes().all(|byte| byte.is_ascii_digit())
        || nonce.len() != NONCE_LENGTH
        || !nonce.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        return None;
    }
    Pid::from_raw(pid.parse::<i32>().ok().filter(|pid| *pid > 1)?)
}

fn prune_dead_snapshots(directory: &File) {
    let Ok(entries) = Dir::read_from(directory) else {
        return;
    };
    for entry in entries.take(SCAN_LIMIT).flatten() {
        let leaf = entry.file_name();
        let Some(pid) = leaf.to_str().ok().and_then(snapshot_owner) else {
            continue;
        };
        // PID reuse only delays cleanup. A live process, including another
        // PaneSkin worker still creating its clone, always keeps its files.
        if test_kill_process(pid) == Err(Errno::SRCH)
            && let Ok(stat) = statat(directory, leaf, AtFlags::SYMLINK_NOFOLLOW)
            && FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
            && stat.st_uid == geteuid().as_raw()
            && stat.st_nlink == 1
        {
            let _ = unlinkat(directory, leaf, AtFlags::empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::process::Command;

    #[test]
    fn expired_snapshot_is_removed_without_touching_live_or_unrelated_files() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("snapshots");
        let directory = crate::graphics_directory::open_private(&parent).unwrap();
        let mut child = Command::new("/bin/sleep").arg("15").spawn().unwrap();
        let expired = parent.join(format!("frames-{}-abcdefghijkl", child.id()));
        let link = parent.join(format!("frames-{}-mnopqrstuvwx", child.id()));
        let hardlink = parent.join(format!("frames-{}-0123456789ab", child.id()));
        let unrelated = parent.join("frames-legacy");
        let current = parent.join(format!("frames-{}-abcdefghijkl", std::process::id()));
        for path in [&expired, &unrelated, &current] {
            std::fs::write(path, b"test pack").unwrap();
        }
        symlink(&unrelated, &link).unwrap();
        std::fs::hard_link(&unrelated, &hardlink).unwrap();

        prune_dead_snapshots(&directory);
        let live_was_retained = expired.is_file();
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        assert!(live_was_retained);
        assert!(expired.is_file());

        let source = File::open(&current).unwrap();
        let snapshot = create_in(&source, &parent, &directory);
        if let Err(error) = snapshot {
            assert!(matches!(
                error.raw_os_error(),
                Some(libc::ENOTSUP | libc::EXDEV)
            ));
        }
        assert!(!expired.exists());
        assert!(link.is_symlink());
        assert!(hardlink.is_file());
        assert!(unrelated.is_file());
        assert!(current.is_file());
    }
}
