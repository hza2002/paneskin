//! Read-only artifact access. Synchronous operations belong on the Assets worker.
//!
//! Readers never create lock files or repair objects. Cooperative publishers/GC
//! must hold the catalog's exclusive lock while changing names or lease inodes.
//! Advisory locks do not prevent a malicious same-user process from changing
//! bytes; frame reads still hash the owned bytes on every use.

use std::fmt;
use std::fs::{File, TryLockError};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Component, Path};

use rustix::fs::{Mode, OFlags, open, openat};
use sha2::{Digest, Sha256};

use super::manifest::{Manifest, ManifestError, ValidatedManifest};
use super::{AssetError, FrameSpec, PackReader, VerifiedPng};

const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;
const READ_CHUNK: usize = 16 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArtifactId(String);

impl ArtifactId {
    pub fn parse(value: &str) -> Result<Self, StoreError> {
        if value.len() != 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(StoreError::InvalidArtifactId);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug)]
pub enum StoreError {
    InvalidPath,
    InvalidArtifactId,
    NotRegular,
    ManifestBounds,
    ManifestHash,
    Busy,
    Io(io::Error),
    Pack(AssetError),
    Manifest(ManifestError),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => {
                f.write_str("cache root must be absolute and contain no parent traversal")
            }
            Self::InvalidArtifactId => {
                f.write_str("artifact ID must be 64 lowercase hexadecimal characters")
            }
            Self::NotRegular => f.write_str("cache leaf is not a regular file"),
            Self::ManifestBounds => {
                f.write_str("cache manifest is empty, oversized, or changed length")
            }
            Self::ManifestHash => f.write_str("cache manifest hash does not match artifact ID"),
            Self::Busy => f.write_str("cache catalog or artifact is busy"),
            Self::Io(error) => write!(f, "cache store I/O failed: {error}"),
            Self::Pack(error) => write!(f, "cache pack failed validation: {error}"),
            Self::Manifest(error) => write!(f, "cache index failed validation: {error}"),
        }
    }
}
impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Pack(error) => Some(error),
            Self::Manifest(error) => Some(error),
            _ => None,
        }
    }
}
impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub struct CacheStore {
    root: File,
}

impl CacheStore {
    /// Opens each absolute directory component without following symlinks.
    /// A symlink alias such as macOS `/tmp` must be resolved by the caller.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(StoreError::InvalidPath);
        }
        let mut root = File::from(open("/", dir_flags(), Mode::empty()).map_err(io::Error::from)?);
        for component in path.components() {
            match component {
                Component::Normal(name) => {
                    root = File::from(
                        openat(&root, name, dir_flags(), Mode::empty()).map_err(io::Error::from)?,
                    )
                }
                Component::RootDir | Component::CurDir => {}
                _ => return Err(StoreError::InvalidPath),
            }
        }
        Ok(Self { root })
    }

    /// Takes only nonblocking shared locks. The catalog lock bridges opening the
    /// artifact and acquiring its lease; the returned handle retains the lease.
    pub fn open_artifact(&self, id: &ArtifactId) -> Result<LeasedPack, StoreError> {
        let catalog = regular_leaf(&self.root, "catalog.lock")?;
        shared_lock(&catalog)?;
        let objects = File::from(
            openat(&self.root, "objects", dir_flags(), Mode::empty()).map_err(io::Error::from)?,
        );
        let object = File::from(
            openat(&objects, id.as_str(), dir_flags(), Mode::empty()).map_err(io::Error::from)?,
        );
        let lease = regular_leaf(&object, "lease.lock")?;
        shared_lock(&lease)?;
        // The artifact lease and directory FD now pin this object against
        // cooperative GC/repair. Do not hold the catalog across reads/hashing.
        drop(catalog);
        let manifest_file = regular_leaf(&object, "manifest.json")?;
        let manifest = read_manifest(&manifest_file)?;
        let actual = Sha256::digest(&manifest);
        let matches = actual.iter().enumerate().all(|(i, byte)| {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            id.0.as_bytes()[2 * i] == HEX[(byte >> 4) as usize]
                && id.0.as_bytes()[2 * i + 1] == HEX[(byte & 15) as usize]
        });
        if !matches {
            return Err(StoreError::ManifestHash);
        }
        let manifest = Manifest::parse(&manifest).map_err(StoreError::Manifest)?;
        let file = regular_leaf(&object, "frames.bin")?;
        let pack = PackReader::new(file, manifest.pack_bytes()).map_err(StoreError::Pack)?;
        Ok(LeasedPack {
            manifest,
            pack,
            _lease: lease,
        })
    }
}

/// A pinned artifact. Dropping this handle closes its pack before its lease.
/// The generated asset index is validated; author bindings/layouts are not interpreted.
pub struct LeasedPack {
    manifest: ValidatedManifest,
    pack: PackReader,
    _lease: File,
}
impl LeasedPack {
    /// Explicit byte-integrity and PNG-header check; no pixel decoding.
    pub fn verify_all(&self) -> Result<(), AssetError> {
        self.pack.verify_pack(self.manifest.pack_hash())?;
        for index in 0..self.manifest.raw().blobs.len() {
            self.read_frame(
                self.manifest
                    .frame(index as u32)
                    .expect("validated blob index"),
            )?;
        }
        Ok(())
    }

    pub fn manifest(&self) -> &ValidatedManifest {
        &self.manifest
    }
    pub fn read_frame(&self, spec: FrameSpec) -> Result<VerifiedPng, AssetError> {
        if !self.manifest.contains_frame(&spec) {
            return Err(AssetError::FrameNotIndexed);
        }
        self.pack.read_frame(spec)
    }
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}
fn regular_leaf(directory: &File, name: &str) -> Result<File, StoreError> {
    // NONBLOCK prevents opening a substituted FIFO from waiting for a writer.
    let file = File::from(
        openat(
            directory,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?,
    );
    if !file.metadata()?.is_file() {
        return Err(StoreError::NotRegular);
    }
    Ok(file)
}
fn shared_lock(file: &File) -> Result<(), StoreError> {
    file.try_lock_shared().map_err(|error| match error {
        TryLockError::WouldBlock => StoreError::Busy,
        TryLockError::Error(error) => StoreError::Io(error),
    })
}
fn read_manifest(file: &File) -> Result<Vec<u8>, StoreError> {
    let length = file.metadata()?.len();
    if length == 0 || length > MAX_MANIFEST_BYTES {
        return Err(StoreError::ManifestBounds);
    }
    let length = usize::try_from(length).map_err(|_| StoreError::ManifestBounds)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(io::Error::other)?;
    bytes.resize(length, 0);
    let mut offset = 0;
    while offset < length {
        let end = length.min(offset + READ_CHUNK);
        match file.read_at(&mut bytes[offset..end], offset as u64) {
            Ok(0) => return Err(StoreError::ManifestBounds),
            Ok(count) => offset += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(StoreError::Io(error)),
        }
    }
    if file.metadata()?.len() != length as u64 {
        return Err(StoreError::ManifestBounds);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    const MANIFEST: &[u8] = include_bytes!("../../../../tests/fixtures/assets/valid.json");
    const PACK: &[u8] = include_bytes!("../../../../tests/fixtures/cache/frames.bin");

    struct Fixture {
        root: PathBuf,
        id: ArtifactId,
    }
    impl Fixture {
        fn new() -> Self {
            let raw = std::env::temp_dir().join(format!(
                "paneskin-store-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&raw).unwrap();
            let root = raw.canonicalize().unwrap();
            let id = ArtifactId::parse(&format!("{:x}", Sha256::digest(MANIFEST))).unwrap();
            let object = root.join("objects").join(id.as_str());
            fs::create_dir_all(&object).unwrap();
            fs::write(root.join("catalog.lock"), []).unwrap();
            fs::write(object.join("lease.lock"), []).unwrap();
            fs::write(object.join("manifest.json"), MANIFEST).unwrap();
            fs::write(object.join("frames.bin"), PACK).unwrap();
            Self { root, id }
        }
        fn object(&self) -> PathBuf {
            self.root.join("objects").join(self.id.as_str())
        }
        fn store(&self) -> CacheStore {
            CacheStore::open(&self.root).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    fn writable(path: &Path) -> File {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap()
    }

    #[test]
    fn reads_fixture_and_keeps_independent_lease_until_drop() {
        let f = Fixture::new();
        let leased = f.store().open_artifact(&f.id).unwrap();
        assert_eq!(leased.manifest().pack_bytes(), PACK.len() as u64);
        let first = include_bytes!("../../../../tests/fixtures/graphics/red.png");
        let png = leased
            .read_frame(FrameSpec {
                offset: 0,
                length: first.len() as u64,
                sha256: Sha256::digest(first).into(),
                width: 16,
                height: 16,
            })
            .unwrap();
        assert_eq!(png.bytes(), first);
        let exclusive = writable(&f.object().join("lease.lock"));
        assert!(matches!(
            exclusive.try_lock(),
            Err(TryLockError::WouldBlock)
        ));
        // Catalog is no longer held after the leased pack is returned.
        writable(&f.root.join("catalog.lock")).try_lock().unwrap();
        drop(leased);
        exclusive.try_lock().unwrap();
    }

    #[test]
    fn busy_catalog_or_artifact_is_explicit_and_reader_never_creates_locks() {
        let f = Fixture::new();
        let catalog = writable(&f.root.join("catalog.lock"));
        catalog.try_lock().unwrap();
        assert!(matches!(
            f.store().open_artifact(&f.id),
            Err(StoreError::Busy)
        ));
        drop(catalog);
        let lease = writable(&f.object().join("lease.lock"));
        lease.try_lock().unwrap();
        assert!(matches!(
            f.store().open_artifact(&f.id),
            Err(StoreError::Busy)
        ));
        drop(lease);
        fs::remove_file(f.object().join("lease.lock")).unwrap();
        assert!(f.store().open_artifact(&f.id).is_err());
        assert!(!f.object().join("lease.lock").exists());
    }

    #[test]
    fn rejects_traversal_ids_relative_roots_and_parent_components() {
        for id in [
            "../a",
            "",
            &"A".repeat(64),
            &"g".repeat(64),
            &"a".repeat(63),
            &"a".repeat(65),
        ] {
            assert!(ArtifactId::parse(id).is_err());
        }
        assert!(matches!(
            CacheStore::open(Path::new(".")),
            Err(StoreError::InvalidPath)
        ));
        let f = Fixture::new();
        assert!(matches!(
            CacheStore::open(&f.root.join("../anything")),
            Err(StoreError::InvalidPath)
        ));
    }

    #[test]
    fn rejects_symlinks_at_root_intermediate_and_every_leaf() {
        let f = Fixture::new();
        let alias = f.root.join("alias");
        symlink(&f.root, &alias).unwrap();
        assert!(CacheStore::open(&alias).is_err());
        assert!(CacheStore::open(&alias.join("objects")).is_err());
        for name in ["catalog.lock", "lease.lock", "manifest.json", "frames.bin"] {
            let f = Fixture::new();
            let leaf = if name == "catalog.lock" {
                f.root.join(name)
            } else {
                f.object().join(name)
            };
            let target = f.root.join("target");
            fs::rename(&leaf, &target).unwrap();
            symlink(&target, &leaf).unwrap();
            assert!(f.store().open_artifact(&f.id).is_err(), "{name}");
        }
        for object_level in [false, true] {
            let f = Fixture::new();
            let original = if object_level {
                f.object()
            } else {
                f.root.join("objects")
            };
            let target = f.root.join("relocated");
            fs::rename(&original, &target).unwrap();
            symlink(&target, &original).unwrap();
            assert!(f.store().open_artifact(&f.id).is_err());
        }
    }

    #[test]
    fn rejects_nonregular_leaves_including_fifo_without_waiting() {
        for fifo in [false, true] {
            let f = Fixture::new();
            let manifest = f.object().join("manifest.json");
            fs::remove_file(&manifest).unwrap();
            if fifo {
                use std::os::unix::ffi::OsStrExt;
                let name = std::ffi::CString::new(manifest.as_os_str().as_bytes()).unwrap();
                // SAFETY: name is a live NUL-terminated path; mkfifo retains no pointer.
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            } else {
                fs::create_dir(&manifest).unwrap();
            }
            assert!(matches!(
                f.store().open_artifact(&f.id),
                Err(StoreError::NotRegular)
            ));
        }
    }

    #[test]
    fn rejects_manifest_hash_length_and_pack_length_mismatch() {
        let f = Fixture::new();
        fs::write(f.object().join("manifest.json"), b"changed").unwrap();
        assert!(matches!(
            f.store().open_artifact(&f.id),
            Err(StoreError::ManifestHash)
        ));
        fs::write(f.object().join("manifest.json"), []).unwrap();
        assert!(matches!(
            f.store().open_artifact(&f.id),
            Err(StoreError::ManifestBounds)
        ));
        writable(&f.object().join("manifest.json"))
            .set_len(MAX_MANIFEST_BYTES + 1)
            .unwrap();
        assert!(matches!(
            f.store().open_artifact(&f.id),
            Err(StoreError::ManifestBounds)
        ));
        fs::write(f.object().join("manifest.json"), MANIFEST).unwrap();
        writable(&f.object().join("frames.bin"))
            .set_len(PACK.len() as u64 + 1)
            .unwrap();
        assert!(matches!(
            f.store().open_artifact(&f.id),
            Err(StoreError::Pack(AssetError::PackLength))
        ));
        // A failed open must release both locks, including failures after the
        // artifact lease was acquired.
        writable(&f.root.join("catalog.lock")).try_lock().unwrap();
        writable(&f.object().join("lease.lock")).try_lock().unwrap();
    }

    #[test]
    fn opened_pack_does_not_reopen_replaced_path() {
        let f = Fixture::new();
        let store = f.store();
        let moved = f.root.join("moved-pack");
        let leased = store.open_artifact(&f.id).unwrap();
        fs::rename(f.object().join("frames.bin"), &moved).unwrap();
        fs::write(f.object().join("frames.bin"), b"replacement").unwrap();
        let first = include_bytes!("../../../../tests/fixtures/graphics/red.png");
        let png = leased
            .read_frame(FrameSpec {
                offset: 0,
                length: first.len() as u64,
                sha256: Sha256::digest(first).into(),
                width: 16,
                height: 16,
            })
            .unwrap();
        assert_eq!(png.bytes(), first);
    }
    #[test]
    fn rejects_unindexed_frame_and_hashed_but_invalid_manifest() {
        let mut f = Fixture::new();
        let leased = f.store().open_artifact(&f.id).unwrap();
        leased.verify_all().unwrap();
        let mut spec = leased.manifest().frame(0).unwrap();
        spec.sha256[0] ^= 1;
        assert!(matches!(
            leased.read_frame(spec),
            Err(AssetError::FrameNotIndexed)
        ));
        drop(leased);
        let previous = f.object();
        let mut manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        manifest["version"]["major"] = 99.into();
        let bytes = serde_json::to_vec(&manifest).unwrap();
        f.id = ArtifactId::parse(&format!("{:x}", Sha256::digest(&bytes))).unwrap();
        fs::rename(previous, f.object()).unwrap();
        fs::write(f.object().join("manifest.json"), bytes).unwrap();
        assert!(matches!(
            f.store().open_artifact(&f.id),
            Err(StoreError::Manifest(_))
        ));
        writable(&f.object().join("lease.lock")).try_lock().unwrap();
    }
}
