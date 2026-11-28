//! Coordinate image IDs among local PaneSkin processes running as one user.

use super::ImageId;
use rustix::fs::{Mode, OFlags, open, openat};
use rustix::process::geteuid;
use std::fs::{DirBuilder, File, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::Path;

const MAX_ATTEMPTS: usize = 32;
const SHARD_MASK: u32 = 0x0fff;

/// Retain until terminal output using this ID, including cleanup, has drained.
/// Terminal images may outlive this lease after disconnect or process death.
#[derive(Debug)]
pub struct ImageIdLease {
    id: ImageId,
    lock: File,
}

impl ImageIdLease {
    /// Reserve outside the session reactor. Contention retries are bounded.
    pub fn reserve() -> io::Result<Self> {
        let path = format!("/tmp/paneskin-graphics-{}", geteuid().as_raw());
        let directory = private_directory(Path::new(&path))?;
        for _ in 0..MAX_ATTEMPTS {
            let id = getrandom::u32().map_err(io::Error::other)?;
            if let Ok(id) = ImageId::new(id)
                && let Some(lease) = try_candidate(&directory, id)?
            {
                return Ok(lease);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "no image ID lease available",
        ))
    }

    pub fn id(&self) -> ImageId {
        self.id
    }
}

impl Drop for ImageIdLease {
    fn drop(&mut self) {
        // An in-progress fork can briefly share the open description.
        let _ = self.lock.unlock();
    }
}

fn private_directory(path: &Path) -> io::Result<File> {
    if let Err(error) = DirBuilder::new().mode(0o700).create(path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    let dir = File::from(open(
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

fn try_candidate(directory: &File, id: ImageId) -> io::Result<Option<ImageIdLease>> {
    // Locking a shard excludes concurrent leases for that ID without creating
    // a file for every random draw. Keep shard inodes stable across sessions.
    let name = format!("{:03x}.lock", id.get() & SHARD_MASK);
    let file = File::from(openat(
        directory,
        name.as_str(),
        OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.uid() != geteuid().as_raw() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    match file.try_lock() {
        Ok(()) => Ok(Some(ImageIdLease { id, lock: file })),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const PROBE_PATH: &str = "PANESKIN_IMAGE_LEASE_TEST_DIRECTORY";

    struct TestDirectory(PathBuf);
    impl TestDirectory {
        fn new() -> Self {
            let nonce = getrandom::u64().unwrap();
            let path = std::env::temp_dir().join(format!("paneskin-image-lease-test-{nonce:016x}"));
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn exclusive_shards_release_on_drop() {
        let root = TestDirectory::new();
        let dir = private_directory(&root.0).unwrap();
        let id = ImageId::new(1).unwrap();
        let lease = try_candidate(&dir, id).unwrap().unwrap();
        assert_eq!(lease.id(), id);
        assert!(try_candidate(&dir, id).unwrap().is_none());
        assert!(
            try_candidate(&dir, ImageId::new(id.get() + SHARD_MASK + 1).unwrap())
                .unwrap()
                .is_none()
        );
        assert!(
            try_candidate(&dir, ImageId::new(id.get() + 1).unwrap())
                .unwrap()
                .is_some()
        );
        drop(lease);
        assert!(try_candidate(&dir, id).unwrap().is_some());
    }

    #[test]
    fn image_lease_probe_process() {
        let Some(path) = std::env::var_os(PROBE_PATH) else {
            return;
        };
        let path = Path::new(&path);
        let dir = private_directory(path).unwrap();
        let _lease = try_candidate(&dir, ImageId::new(1).unwrap())
            .unwrap()
            .unwrap();
        File::create(path.join("ready")).unwrap();
        std::thread::sleep(Duration::from_secs(10));
    }

    #[test]
    fn process_death_releases_lease() {
        let root = TestDirectory::new();
        let dir = private_directory(&root.0).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "graphics::id_lease::tests::image_lease_probe_process",
            ])
            .env(PROBE_PATH, &root.0)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let marker = root.0.join("ready");
        while !marker.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let id = ImageId::new(1).unwrap();
        let occupied = try_candidate(&dir, id);
        child.kill().unwrap();
        let status = child.wait().unwrap();
        assert!(!status.success());
        assert!(marker.exists());
        assert!(occupied.unwrap().is_none());
        assert!(try_candidate(&dir, id).unwrap().is_some());
    }
}
