//! Read-only artifact access. Synchronous operations belong on the Assets worker.
//!
//! Readers never create lock files or repair objects. Cooperative publishers/GC
//! must hold the catalog's exclusive lock while changing names or lease inodes.
//! Advisory locks do not prevent a malicious same-user process from changing
//! bytes; frame reads still hash the complete range on every use.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{File, TryLockError};
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Component, Path};
use std::sync::Arc;

use rustix::fs::{Mode, OFlags, open, openat};
use sha2::{Digest, Sha256};

use super::manifest::{Manifest, ManifestError, ValidatedManifest};
use super::selection::{
    MAX_OPEN_PROFILES, MAX_SELECTION_BYTES, SelectedPacks, SelectedProfile, SelectedProfiles,
    Selection,
};
use super::{AssetError, FrameSpec, PackReader, VerifiedPng, lowercase_digest, valid_name};

pub mod maintenance;
#[cfg(target_os = "macos")]
mod snapshots;

const MAX_MANIFEST_BYTES: u64 = super::manifest::MANIFEST_LIMIT as u64;
const MAX_REFERENCE_BYTES: u64 = 256;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArtifactId(String);

impl ArtifactId {
    pub fn parse(value: &str) -> Result<Self, StoreError> {
        if !lowercase_digest(value) {
            return Err(StoreError::InvalidArtifactId);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Identifies build inputs, independently of the artifact's output identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BuildKey(String);
impl BuildKey {
    pub fn parse(value: &str) -> Result<Self, StoreError> {
        if !lowercase_digest(value) {
            return Err(StoreError::InvalidBuildKey);
        }
        Ok(Self(value.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildReference {
    artifact_id: String,
}

// Only constructed while holding the catalog shared lock. Keeps the directory
// and its lease together when the catalog is released before disk hashing.
struct PinnedArtifact {
    directory: File,
    lease: CacheLock,
    id: ArtifactId,
}

// A concurrent fork may keep the open file description alive until exec.
// Explicitly end the lock at the end of its owning operation or pack.
struct CacheLock(File);

impl CacheLock {
    fn shared(file: File) -> Result<Self, StoreError> {
        file.try_lock_shared().map_err(lock_error)?;
        Ok(Self(file))
    }

    fn exclusive(file: File) -> Result<Self, StoreError> {
        file.try_lock().map_err(lock_error)?;
        Ok(Self(file))
    }
}

impl Drop for CacheLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[derive(Debug)]
pub enum StoreError {
    InvalidPath,
    InvalidArtifactId,
    InvalidBuildKey,
    ReferenceBounds,
    InvalidReference,
    BuildKeyMismatch,
    SelectionBounds,
    InvalidSelection,
    SelectionSource,
    ProfileMissing,
    InvalidLease,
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
        f.write_str(match self {
            Self::InvalidPath => "cache root must be absolute and contain no parent traversal",
            Self::InvalidArtifactId => "artifact ID must be 64 lowercase hexadecimal characters",
            Self::InvalidBuildKey => "build key must be 64 lowercase hexadecimal characters",
            Self::ReferenceBounds => "cache reference is empty, oversized, or changed length",
            Self::InvalidReference => "cache reference is not a strict artifact reference",
            Self::BuildKeyMismatch => "artifact build key does not match the requested build",
            Self::SelectionBounds => "cache selection is empty, oversized, or changed length",
            Self::InvalidSelection => "invalid cache selection or mismatched profile checksum",
            Self::SelectionSource => "cache selection is outdated or belongs to a different source",
            Self::ProfileMissing => "requested profile is absent from the cache selection",
            Self::InvalidLease => "artifact lease must be an empty, dedicated file",
            Self::NotRegular => "cache leaf is not a regular file",
            Self::ManifestBounds => "cache manifest is empty, oversized, or changed length",
            Self::ManifestHash => "cache manifest hash does not match artifact ID",
            Self::Busy => "cache catalog or artifact is busy",
            Self::Io(error) => return write!(f, "cache store I/O failed: {error}"),
            Self::Pack(error) => return write!(f, "cache pack failed validation: {error}"),
            Self::Manifest(error) => return write!(f, "cache index failed validation: {error}"),
        })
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
                Component::Normal(name) => root = directory(&root, name)?,
                Component::RootDir | Component::CurDir => {}
                _ => return Err(StoreError::InvalidPath),
            }
        }
        Ok(Self { root })
    }

    /// Takes only nonblocking shared locks. The catalog lock bridges opening the
    /// artifact and acquiring its lease; the returned handle retains the lease.
    pub fn open_artifact(&self, id: &ArtifactId) -> Result<LeasedPack, StoreError> {
        let catalog = self.shared_catalog()?;
        let pinned = self.pin_artifact(id)?;
        drop(catalog);
        Self::load_pinned(pinned, None)
    }

    /// Resolves a bounded build reference and pins that exact artifact under a
    /// single catalog lock. Reference updates do not retarget existing handles.
    pub fn open_build(&self, key: &BuildKey) -> Result<LeasedPack, StoreError> {
        let catalog = self.shared_catalog()?;
        let refs = directory(&self.root, "refs")?;
        let pinned = self.pin_build(&refs, key)?;
        drop(catalog);
        Self::load_pinned(pinned, Some(key))
    }

    /// Freeze one selection and all its build references under a shared catalog
    /// lock. The returned packs own their leases and verify index identity before
    /// return. Callers can separately verify all PNG payloads.
    pub fn open_selection(
        &self,
        name: &str,
        expected_source_stamp: &str,
    ) -> Result<SelectedPacks, StoreError> {
        if !valid_name(name) || !lowercase_digest(expected_source_stamp) {
            return Err(StoreError::InvalidSelection);
        }
        let catalog = self.shared_catalog()?;
        let selection = self.read_selection(name, expected_source_stamp)?;
        selection.check_all_profiles(name)?;
        let refs = directory(&self.root, "refs")?;
        let pinned = selection
            .profiles()
            .values()
            .map(|key| self.pin_build(&refs, key))
            .collect::<Result<Vec<_>, _>>()?;
        drop(catalog);

        let packs = selection
            .profiles()
            .iter()
            .zip(pinned)
            .map(|((profile, key), pack)| {
                Ok((profile.clone(), Self::load_pinned(pack, Some(key))?))
            })
            .collect::<Result<BTreeMap<_, _>, StoreError>>()?;
        Ok(SelectedPacks::new(selection, packs))
    }

    /// Open only the requested profiles from one catalog snapshot. This is a
    /// synchronous worker operation, not a Session-reactor API. All selected
    /// references are resolved and leased before releasing the catalog lock;
    /// manifests are loaded afterward. A profile failure stays in its slot.
    pub fn open_profiles(
        &self,
        name: &str,
        expected_source_stamp: &str,
        profiles: &[String],
    ) -> Result<SelectedProfiles, StoreError> {
        if !valid_name(name)
            || !lowercase_digest(expected_source_stamp)
            || profiles.is_empty()
            || profiles.len() > MAX_OPEN_PROFILES
            || profiles.iter().any(|profile| !valid_name(profile))
            || profiles.iter().collect::<BTreeSet<_>>().len() != profiles.len()
        {
            return Err(StoreError::InvalidSelection);
        }
        let catalog = self.shared_catalog()?;
        let selection = self.read_selection(name, expected_source_stamp)?;
        let refs = directory(&self.root, "refs")?;
        let pinned = profiles
            .iter()
            .map(|profile| {
                let key = selection.checked_key(name, profile)?;
                let pack = self.pin_build(&refs, key)?;
                Ok((key, pack))
            })
            .collect::<Vec<_>>();
        drop(catalog);
        let packs =
            profiles
                .iter()
                .cloned()
                .zip(pinned.into_iter().map(|result| {
                    result.and_then(|(key, pack)| Self::load_pinned(pack, Some(key)))
                }))
                .map(|(name, pack)| SelectedProfile { name, pack })
                .collect();
        Ok(SelectedProfiles::new(selection, packs))
    }

    // Caller holds the catalog shared lock and has validated the name/stamp.
    fn read_selection(
        &self,
        name: &str,
        expected_source_stamp: &str,
    ) -> Result<Selection, StoreError> {
        let themes = directory(&self.root, "themes")?;
        let file = regular_leaf(&themes, &format!("{name}.json"))?;
        let bytes = read_bounded(&file, MAX_SELECTION_BYTES, StoreError::SelectionBounds)?;
        let selection = Selection::parse(&bytes)?;
        if selection.source_stamp() != expected_source_stamp {
            return Err(StoreError::SelectionSource);
        }
        Ok(selection)
    }

    fn shared_catalog(&self) -> Result<CacheLock, StoreError> {
        CacheLock::shared(regular_leaf(&self.root, "catalog.lock")?)
    }

    // Caller holds the catalog lock through the reference lookup and lease.
    fn pin_build(&self, refs: &File, key: &BuildKey) -> Result<PinnedArtifact, StoreError> {
        let id = read_reference(refs, &format!("{}.json", key.as_str()))?;
        self.pin_artifact(&id)
    }

    // Caller already holds the catalog lock; never acquire a second lock FD.
    fn pin_artifact(&self, id: &ArtifactId) -> Result<PinnedArtifact, StoreError> {
        let objects = directory(&self.root, "objects")?;
        let object = directory(&objects, id.as_str())?;
        let lease = CacheLock::shared(open_lease(&object)?)?;
        Ok(PinnedArtifact {
            directory: object,
            lease,
            id: id.clone(),
        })
    }

    fn load_pinned(
        pinned: PinnedArtifact,
        requested_key: Option<&BuildKey>,
    ) -> Result<LeasedPack, StoreError> {
        let PinnedArtifact {
            directory: object,
            lease,
            id,
        } = pinned;
        let manifest_file = regular_leaf(&object, "manifest.json")?;
        let manifest = read_bounded(
            &manifest_file,
            MAX_MANIFEST_BYTES,
            StoreError::ManifestBounds,
        )?;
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
        if requested_key.is_some_and(|key| manifest.raw().build_key != key.as_str()) {
            return Err(StoreError::BuildKeyMismatch);
        }
        let file = regular_leaf(&object, "frames.bin")?;
        let pack = PackReader::new(file, manifest.pack_bytes()).map_err(StoreError::Pack)?;
        Ok(LeasedPack {
            id,
            manifest: Arc::new(manifest),
            pack,
            #[cfg(target_os = "macos")]
            snapshot: None,
            _lease: lease,
        })
    }
}

/// A pinned artifact. Dropping this handle closes its pack before its lease.
/// The generated asset index is validated; author bindings/layouts are not interpreted.
pub struct LeasedPack {
    id: ArtifactId,
    manifest: Arc<ValidatedManifest>,
    pack: PackReader,
    #[cfg(target_os = "macos")]
    snapshot: Option<snapshots::Snapshot>,
    _lease: CacheLock,
}
impl LeasedPack {
    /// Keep Ghostty's pathname tied to the exact inode whose frame bytes we verify.
    /// Other filesystems and platforms retain the original verified inline reader.
    #[cfg(target_os = "macos")]
    fn snapshot_for_terminal(&mut self) -> io::Result<()> {
        let (file, snapshot) = snapshots::create(&self.pack.file)?;
        self.pack.file = file;
        self.snapshot = Some(snapshot);
        Ok(())
    }

    pub(super) fn enable_local_file(&mut self) {
        #[cfg(target_os = "macos")]
        let _ = self.snapshot_for_terminal();
    }

    pub(super) fn local_path(&self) -> Option<Arc<Path>> {
        #[cfg(target_os = "macos")]
        return self.snapshot.as_ref().map(snapshots::Snapshot::path);
        #[cfg(not(target_os = "macos"))]
        None
    }

    pub fn artifact_id(&self) -> &ArtifactId {
        &self.id
    }
    /// Explicit byte-integrity and PNG-header check; no pixel decoding.
    pub fn verify_all(&self) -> Result<(), AssetError> {
        let mut digest = Sha256::new();
        let mut bytes = Vec::new();
        let mut first_error = None;
        for (index, spec) in self.manifest.frames_in_pack_order() {
            self.pack.read_frame_bytes(spec, &mut bytes)?;
            digest.update(&bytes);
            // Preserve diagnostic order: pack hash first, then the earliest
            // failing manifest entry even if the file stores it last.
            if first_error.as_ref().is_none_or(|(i, _)| index < *i)
                && let Err(error) = PackReader::check_frame(spec, &bytes)
            {
                first_error = Some((index, error));
            }
        }
        if <[u8; 32]>::from(digest.finalize()) != self.manifest.pack_hash() {
            return Err(AssetError::PackHashMismatch);
        }
        first_error.map_or(Ok(()), |(_, error)| Err(error))
    }

    pub fn manifest(&self) -> &ValidatedManifest {
        &self.manifest
    }
    // The worker retains exclusive file/lease ownership. Sharing metadata does
    // not extend the pack's lease lifetime or move its file handles to consumers.
    pub(crate) fn shared_manifest(&self) -> Arc<ValidatedManifest> {
        self.manifest.clone()
    }
    fn indexed(&self, spec: FrameSpec) -> Result<&PackReader, AssetError> {
        if !self.manifest.contains_frame(&spec) {
            return Err(AssetError::FrameNotIndexed);
        }
        Ok(&self.pack)
    }

    pub fn read_frame(&self, spec: FrameSpec) -> Result<VerifiedPng, AssetError> {
        self.indexed(spec)?.read_frame(spec)
    }

    #[cfg(feature = "graphics-lab")]
    pub(super) fn verify_range(&self, spec: FrameSpec) -> Result<super::VerifiedRange, AssetError> {
        self.indexed(spec)?.verify_range(spec)
    }
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

// Only single names from validated identifiers, directory entries or path components.
fn directory(parent: &File, name: impl rustix::path::Arg) -> Result<File, StoreError> {
    Ok(File::from(
        openat(parent, name, dir_flags(), Mode::empty()).map_err(io::Error::from)?,
    ))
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
fn open_lease(object: &File) -> Result<File, StoreError> {
    let lease = regular_leaf(object, "lease.lock")?;
    let metadata = lease.metadata()?;
    if metadata.len() != 0 || metadata.nlink() != 1 {
        return Err(StoreError::InvalidLease);
    }
    Ok(lease)
}

fn lock_error(error: TryLockError) -> StoreError {
    match error {
        TryLockError::WouldBlock => StoreError::Busy,
        TryLockError::Error(error) => StoreError::Io(error),
    }
}

fn read_reference(refs: &File, name: &str) -> Result<ArtifactId, StoreError> {
    let file = regular_leaf(refs, name)?;
    let bytes = read_bounded(&file, MAX_REFERENCE_BYTES, StoreError::ReferenceBounds)?;
    let reference: BuildReference =
        super::parse_record(&bytes).ok_or(StoreError::InvalidReference)?;
    ArtifactId::parse(&reference.artifact_id).map_err(|_| StoreError::InvalidReference)
}

fn read_bounded(file: &File, limit: u64, bounds: StoreError) -> Result<Vec<u8>, StoreError> {
    let length = file.metadata()?.len();
    if length == 0 || length > limit {
        return Err(bounds);
    }
    let Ok(length) = usize::try_from(length) else {
        return Err(bounds);
    };
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(io::Error::other)?;
    bytes.resize(length, 0);
    let mut offset = 0;
    while offset < length {
        let end = length.min(offset + super::READ_CHUNK_BYTES);
        match file.read_at(&mut bytes[offset..end], offset as u64) {
            Ok(0) => return Err(bounds),
            Ok(count) => offset += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(StoreError::Io(error)),
        }
    }
    if file.metadata()?.len() != length as u64 {
        return Err(bounds);
    }
    Ok(bytes)
}

// A pre_exec test child can inherit a lock's open file description until exec,
// even with CLOEXEC. Keep fixtures concurrent, excluding only those forks so
// immediate reacquisition still tests the actual reader/collector drop paths.
#[cfg(test)]
pub(crate) static CACHE_TEST_FORK_GUARD: std::sync::RwLock<()> = std::sync::RwLock::new(());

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
        _no_fork: std::sync::RwLockReadGuard<'static, ()>,
    }
    impl Fixture {
        fn new() -> Self {
            Self::with_manifest(MANIFEST)
        }
        fn with_manifest(manifest: &[u8]) -> Self {
            let raw = std::env::temp_dir().join(format!(
                "paneskin-store-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&raw).unwrap();
            let root = raw.canonicalize().unwrap();
            let id = ArtifactId::parse(&format!("{:x}", Sha256::digest(manifest))).unwrap();
            let object = root.join("objects").join(id.as_str());
            fs::create_dir_all(&object).unwrap();
            fs::write(root.join("catalog.lock"), []).unwrap();
            fs::write(object.join("lease.lock"), []).unwrap();
            fs::write(object.join("manifest.json"), manifest).unwrap();
            fs::write(object.join("frames.bin"), PACK).unwrap();
            Self {
                root,
                id,
                _no_fork: CACHE_TEST_FORK_GUARD.read().unwrap(),
            }
        }
        fn object(&self) -> PathBuf {
            self.root.join("objects").join(self.id.as_str())
        }
        fn store(&self) -> CacheStore {
            CacheStore::open(&self.root).unwrap()
        }
        fn key(&self) -> BuildKey {
            let manifest = Manifest::parse(MANIFEST).unwrap();
            BuildKey::parse(&manifest.raw().build_key).unwrap()
        }
        fn reference_path(&self, key: &BuildKey) -> PathBuf {
            self.root
                .join("refs")
                .join(format!("{}.json", key.as_str()))
        }
        fn set_reference(&self, key: &BuildKey, id: &ArtifactId) {
            let catalog = writable(&self.root.join("catalog.lock"));
            catalog.try_lock().unwrap();
            fs::create_dir_all(self.root.join("refs")).unwrap();
            let temporary = self.root.join("refs").join("next");
            fs::write(
                &temporary,
                serde_json::to_vec(&serde_json::json!({"artifact_id":id.as_str()})).unwrap(),
            )
            .unwrap();
            fs::rename(temporary, self.reference_path(key)).unwrap();
            // End this synthetic writer's lock even if a concurrent fork still
            // holds an inherited descriptor before exec closes it.
            catalog.unlock().unwrap();
        }
    }
    fn selection_json(key: &BuildKey) -> serde_json::Value {
        serde_json::json!({
            "version": 1,
            "source_stamp": "a".repeat(64),
            "toolchain_fingerprint": "b".repeat(64),
            "profiles": {"default": key.as_str()}
        })
    }

    fn replace_selection(fixture: &Fixture, bytes: &[u8]) {
        let catalog = writable(&fixture.root.join("catalog.lock"));
        catalog.try_lock().unwrap();
        let themes = fixture.root.join("themes");
        fs::create_dir_all(&themes).unwrap();
        fs::write(themes.join("next"), bytes).unwrap();
        fs::rename(themes.join("next"), themes.join("test.json")).unwrap();
        catalog.unlock().unwrap();
    }

    #[test]
    fn selection_stays_pinned_after_atomic_replacement() {
        let fixture = Fixture::new();
        let key = fixture.key();
        fixture.set_reference(&key, &fixture.id);
        let mut record = selection_json(&key);
        replace_selection(&fixture, &serde_json::to_vec(&record).unwrap());
        let store = fixture.store();
        let old = store.open_selection("test", &"a".repeat(64)).unwrap();
        record["profiles"] = serde_json::json!({"next": key.as_str()});
        replace_selection(&fixture, &serde_json::to_vec(&record).unwrap());
        let next = store.open_selection("test", &"a".repeat(64)).unwrap();
        assert!(old.selection().profiles().contains_key("default"));
        assert!(next.selection().profiles().contains_key("next"));
        assert_eq!(old.selection().toolchain_fingerprint(), "b".repeat(64));
        assert_eq!(old.packs()["default"].artifact_id(), &fixture.id);
        old.packs()["default"].verify_all().unwrap();
        assert!(
            writable(&fixture.object().join("lease.lock"))
                .try_lock()
                .is_err()
        );
    }

    #[test]
    fn profile_checksums_bind_each_key_and_isolate_optional_failures() {
        let fixture = Fixture::new();
        let key = fixture.key();
        fixture.set_reference(&key, &fixture.id);
        let mut record = selection_json(&key);
        record["version"] = serde_json::json!(2);
        record["profile_checksums"] = serde_json::json!({
            "default": "3740244bc1603e00b86afbe473675889417e043651a98004f384023cbf07291a"
        });
        replace_selection(&fixture, &serde_json::to_vec(&record).unwrap());
        let store = fixture.store();
        let stamp = "a".repeat(64);
        assert!(store.open_selection("test", &stamp).is_ok());
        record["profile_checksums"]["optional"] = record["profile_checksums"]["default"].clone();
        replace_selection(&fixture, &serde_json::to_vec(&record).unwrap());
        assert!(store.open_selection("test", &stamp).is_err());
        record["profiles"]["optional"] = record["profiles"]["default"].clone();
        replace_selection(&fixture, &serde_json::to_vec(&record).unwrap());
        assert!(store.open_selection("test", &stamp).is_err());
        let (_, slots) = store
            .open_profiles("test", &stamp, &["default".into(), "optional".into()])
            .unwrap()
            .into_parts();
        assert!(slots[0].pack.is_ok());
        assert!(slots[1].pack.is_err());
    }

    #[test]
    fn runtime_profiles_skip_unused_refs_and_isolate_missing_profiles() {
        let fixture = Fixture::new();
        let key = fixture.key();
        fixture.set_reference(&key, &fixture.id);
        let mut record = selection_json(&key);
        record["profiles"]["unused"] = serde_json::json!("e".repeat(64));
        replace_selection(&fixture, &serde_json::to_vec(&record).unwrap());
        let names = vec!["missing".to_owned(), "default".to_owned()];
        let (snapshot, mut packs) = fixture
            .store()
            .open_profiles("test", &"a".repeat(64), &names)
            .unwrap()
            .into_parts();
        assert!(snapshot.profiles().contains_key("unused"));
        assert_eq!(packs[0].name, "missing");
        assert!(matches!(packs[0].pack, Err(StoreError::ProfileMissing)));
        let SelectedProfile { name, pack: usable } = packs.pop().unwrap();
        assert_eq!(name, "default");
        let usable = usable.unwrap();
        assert_eq!(usable.artifact_id(), &fixture.id);
        usable.verify_all().unwrap();
        assert!(
            !fixture
                .reference_path(&BuildKey::parse(&"e".repeat(64)).unwrap())
                .exists()
        );
        // The full maintenance check still rejects that broken unused profile.
        assert!(
            fixture
                .store()
                .open_selection("test", &"a".repeat(64))
                .is_err()
        );
        writable(&fixture.root.join("catalog.lock"))
            .try_lock()
            .unwrap();
    }

    #[test]
    fn runtime_profiles_preserve_requested_order_and_pinned_reference_snapshot() {
        let fixture = Fixture::new();
        let key = fixture.key();
        fixture.set_reference(&key, &fixture.id);
        let compact_key = BuildKey::parse(&"d".repeat(64)).unwrap();
        let mut alternate: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        alternate["build_key"] = serde_json::json!(compact_key.as_str());
        let bytes = serde_json::to_vec(&alternate).unwrap();
        let compact_id = ArtifactId::parse(&format!("{:x}", Sha256::digest(&bytes))).unwrap();
        let compact_object = fixture.root.join("objects").join(compact_id.as_str());
        fs::create_dir(&compact_object).unwrap();
        fs::write(compact_object.join("lease.lock"), []).unwrap();
        fs::write(compact_object.join("manifest.json"), bytes).unwrap();
        fs::write(compact_object.join("frames.bin"), PACK).unwrap();
        fixture.set_reference(&compact_key, &compact_id);
        let mut record = selection_json(&key);
        record["profiles"]["compact"] = serde_json::json!(compact_key.as_str());
        replace_selection(&fixture, &serde_json::to_vec(&record).unwrap());
        let names = vec!["compact".to_owned(), "default".to_owned()];
        let (_, packs) = fixture
            .store()
            .open_profiles("test", &"a".repeat(64), &names)
            .unwrap()
            .into_parts();
        assert_eq!(packs[0].name, "compact");
        assert_eq!(packs[0].pack.as_ref().unwrap().artifact_id(), &compact_id);
        assert_eq!(packs[1].pack.as_ref().unwrap().artifact_id(), &fixture.id);

        // A publisher can replace the selection/ref while the old leases live.
        fixture.set_reference(&compact_key, &fixture.id);
        replace_selection(
            &fixture,
            &serde_json::to_vec(&selection_json(&key)).unwrap(),
        );
        for profile in &packs {
            profile.pack.as_ref().unwrap().verify_all().unwrap();
        }
        assert!(
            writable(&compact_object.join("lease.lock"))
                .try_lock()
                .is_err()
        );
        let (_, newer) = fixture
            .store()
            .open_profiles("test", &"a".repeat(64), &names)
            .unwrap()
            .into_parts();
        assert!(matches!(newer[0].pack, Err(StoreError::ProfileMissing)));
        assert!(newer[1].pack.is_ok());
        drop(packs);
        writable(&compact_object.join("lease.lock"))
            .try_lock()
            .unwrap();
    }

    #[test]
    fn runtime_profiles_reject_invalid_requests_before_opening_catalog() {
        let fixture = Fixture::new();
        fs::remove_file(fixture.root.join("catalog.lock")).unwrap();
        for names in [
            vec![],
            vec!["../default".into()],
            vec!["default".into(), "default".into()],
            (0..=MAX_OPEN_PROFILES)
                .map(|i| format!("profile{i}"))
                .collect(),
        ] {
            assert!(matches!(
                fixture
                    .store()
                    .open_profiles("test", &"a".repeat(64), &names),
                Err(StoreError::InvalidSelection)
            ));
        }
        assert!(!fixture.root.join("catalog.lock").exists());
    }

    #[test]
    fn selection_fails_closed_before_resolving_an_invalid_record() {
        let fixture = Fixture::new();
        let key = fixture.key();
        let store = fixture.store();
        let stamp = "a".repeat(64);
        let mut record = selection_json(&key);
        assert!(matches!(
            store.open_selection("test", &stamp),
            Err(StoreError::Io(_))
        ));
        assert!(!fixture.root.join("themes").exists());

        let positional = serde_json::json!([
            record["version"],
            record["source_stamp"],
            record["toolchain_fingerprint"],
            record["profiles"]
        ]);
        replace_selection(&fixture, &serde_json::to_vec(&positional).unwrap());
        assert!(matches!(
            store.open_selection("test", &stamp),
            Err(StoreError::InvalidSelection)
        ));

        replace_selection(&fixture, &serde_json::to_vec(&record).unwrap());
        assert!(matches!(
            store.open_selection("test", &"c".repeat(64)),
            Err(StoreError::SelectionSource)
        ));
        record["version"] = serde_json::json!(2);
        replace_selection(&fixture, &serde_json::to_vec(&record).unwrap());
        assert!(matches!(
            store.open_selection("test", &stamp),
            Err(StoreError::InvalidSelection)
        ));

        let mut duplicate = serde_json::to_string(&selection_json(&key)).unwrap();
        let repeated = format!(r#""default":"{0}","default":"{0}""#, key.as_str());
        duplicate = duplicate.replace(&format!(r#""default":"{}""#, key.as_str()), &repeated);
        replace_selection(&fixture, duplicate.as_bytes());
        assert!(matches!(
            store.open_selection("test", &stamp),
            Err(StoreError::InvalidSelection)
        ));

        let mut record = selection_json(&key);
        for i in 0..32 {
            record["profiles"][format!("profile{i}")] = serde_json::json!(key.as_str());
        }
        let excess_profiles = serde_json::to_vec(&record).unwrap();
        assert!(excess_profiles.len() < MAX_SELECTION_BYTES as usize);
        replace_selection(&fixture, &excess_profiles);
        assert!(matches!(
            store.open_selection("test", &stamp),
            Err(StoreError::InvalidSelection)
        ));
        replace_selection(&fixture, &vec![b' '; MAX_SELECTION_BYTES as usize + 1]);
        assert!(matches!(
            store.open_selection("test", &stamp),
            Err(StoreError::SelectionBounds)
        ));
        assert!(!fixture.root.join("refs").exists());
    }

    #[test]
    fn selection_refuses_symlinks_missing_lock_and_mismatched_reference() {
        let fixture = Fixture::new();
        let key = BuildKey::parse(&"e".repeat(64)).unwrap();
        let stamp = "a".repeat(64);
        fixture.set_reference(&key, &fixture.id);
        replace_selection(
            &fixture,
            &serde_json::to_vec(&selection_json(&key)).unwrap(),
        );
        let store = fixture.store();
        assert!(matches!(
            store.open_selection("test", &stamp),
            Err(StoreError::BuildKeyMismatch)
        ));
        assert!(matches!(
            store.open_selection("../test", &stamp),
            Err(StoreError::InvalidSelection)
        ));

        let themes = fixture.root.join("themes");
        let selection = themes.join("test.json");
        fs::rename(&selection, themes.join("actual")).unwrap();
        symlink("actual", &selection).unwrap();
        assert!(store.open_selection("test", &stamp).is_err());
        fs::remove_file(&selection).unwrap();
        fs::rename(themes.join("actual"), &selection).unwrap();
        fs::rename(&themes, fixture.root.join("redirected")).unwrap();
        symlink("redirected", &themes).unwrap();
        assert!(store.open_selection("test", &stamp).is_err());

        let catalog = fixture.root.join("catalog.lock");
        fs::remove_file(&catalog).unwrap();
        assert!(matches!(
            store.open_selection("test", &stamp),
            Err(StoreError::Io(_))
        ));
        assert!(!catalog.exists());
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
    fn rejects_nonempty_or_shared_lease_inodes() {
        for shared in [true, false] {
            let f = Fixture::new();
            let lease = f.object().join("lease.lock");
            if shared {
                fs::hard_link(&lease, f.root.join("other")).unwrap();
            } else {
                fs::write(&lease, b"x").unwrap();
            }
            assert!(matches!(
                f.store().open_artifact(&f.id),
                Err(StoreError::InvalidLease)
            ));
            fs::create_dir(f.root.join("refs")).unwrap();
            let report = f.store().collect_unreferenced().unwrap();
            assert_eq!(report.retained_unrecognized, 1);
            assert!(lease.exists());
        }
    }

    // A fork can inherit the same open file description until exec. Keep
    // those duplicates alive across the competing writer's nonblocking lock.
    #[test]
    fn inherited_descriptors_do_not_extend_a_catalog_read() {
        for copies in [1, 2, 16] {
            let f = Fixture::new();
            let store = f.store();
            let first = store.shared_catalog().unwrap();
            let second = store.shared_catalog().unwrap();
            let inherited: Vec<_> = (0..copies).map(|_| first.0.try_clone().unwrap()).collect();
            let writer = writable(&f.root.join("catalog.lock"));
            drop(first);
            assert!(matches!(writer.try_lock(), Err(TryLockError::WouldBlock)));
            drop(second);
            writer.try_lock().unwrap();
            drop(inherited);
        }
    }

    #[test]
    fn inherited_descriptors_do_not_extend_the_last_pack_lease() {
        for copies in [1, 2, 16] {
            let f = Fixture::new();
            let store = f.store();
            let pack = store.open_artifact(&f.id).unwrap();
            let inherited: Vec<_> = (0..copies)
                .map(|_| pack._lease.0.try_clone().unwrap())
                .collect();
            let collector = writable(&f.object().join("lease.lock"));
            assert!(matches!(
                collector.try_lock(),
                Err(TryLockError::WouldBlock)
            ));
            drop(pack);
            collector.try_lock().unwrap();
            drop(inherited);
        }
    }

    #[test]
    fn inherited_descriptors_do_not_extend_exclusive_collection_locks() {
        let f = Fixture::new();
        for path in [f.root.join("catalog.lock"), f.object().join("lease.lock")] {
            let guard = CacheLock::exclusive(writable(&path)).unwrap();
            let inherited = guard.0.try_clone().unwrap();
            let reader = File::open(path).unwrap();
            assert!(matches!(
                reader.try_lock_shared(),
                Err(TryLockError::WouldBlock)
            ));
            drop(guard);
            reader.try_lock_shared().unwrap();
            drop(inherited);
        }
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
        catalog.unlock().unwrap();
        drop(catalog);
        let lease = writable(&f.object().join("lease.lock"));
        lease.try_lock().unwrap();
        assert!(matches!(
            f.store().open_artifact(&f.id),
            Err(StoreError::Busy)
        ));
        lease.unlock().unwrap();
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
        drop(f); // Release the read guard before constructing the next fixture.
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
    fn full_check_reports_frame_errors_in_manifest_order() {
        let mut manifest: Manifest = serde_json::from_slice(MANIFEST).unwrap();
        manifest.blobs.reverse();
        manifest.clips[0].variants[0].frame_blob_indices = vec![0, 0];
        manifest.blobs[0].sha256 = "0".repeat(64);
        manifest.blobs[1].width += 1; // Earlier in the file, later in the manifest.
        let f = Fixture::with_manifest(&serde_json::to_vec(&manifest).unwrap());
        let leased = f.store().open_artifact(&f.id).unwrap();
        assert!(matches!(leased.verify_all(), Err(AssetError::HashMismatch)));
    }

    #[test]
    fn full_check_reports_pack_corruption_before_frame_errors() {
        let f = Fixture::new();
        let leased = f.store().open_artifact(&f.id).unwrap();
        let pack = writable(&f.object().join("frames.bin"));
        pack.write_all_at(b"!", 0).unwrap();
        assert!(matches!(
            leased.verify_all(),
            Err(AssetError::PackHashMismatch)
        ));
        assert!(matches!(
            leased.read_frame(leased.manifest().frame(0).unwrap()),
            Err(AssetError::HashMismatch)
        ));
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
    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_snapshot_survives_name_replacement_and_writes_to_original_inode() {
        let f = Fixture::new();
        let original = f.object().join("frames.bin");
        let moved = f.root.join("moved-pack");
        let mut leased = f.store().open_artifact(&f.id).unwrap();
        fs::rename(&original, &moved).unwrap();
        fs::write(&original, b"replacement").unwrap();
        match leased.snapshot_for_terminal() {
            Ok(()) => {}
            // The production path also stays inline on volumes without clones.
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EXDEV)) => {
                assert!(leased.local_path().is_none());
                leased.verify_all().unwrap();
                return;
            }
            Err(e) => panic!("could not snapshot the test pack: {e}"),
        }
        let path = leased.local_path().unwrap();
        fs::write(moved, b"changed").unwrap();
        leased.verify_all().unwrap();
        assert_eq!(fs::read(&path).unwrap(), PACK);
        drop(leased);
        assert!(!path.exists());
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

    #[test]
    fn reference_updates_select_new_artifact_without_retargeting_old_lease() {
        let f = Fixture::new();
        let key = f.key();
        f.set_reference(&key, &f.id);
        let store = f.store();
        let old = store.open_build(&key).unwrap();
        assert_eq!(old.artifact_id(), &f.id);
        assert_eq!(old.manifest().raw().builder.version, "1");

        let mut next: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        next["builder"]["version"] = "2".into();
        let next = serde_json::to_vec(&next).unwrap();
        let new_id = ArtifactId::parse(&format!("{:x}", Sha256::digest(&next))).unwrap();
        let new_object = f.root.join("objects").join(new_id.as_str());
        fs::create_dir(&new_object).unwrap();
        fs::write(new_object.join("lease.lock"), []).unwrap();
        fs::write(new_object.join("manifest.json"), next).unwrap();
        fs::write(new_object.join("frames.bin"), PACK).unwrap();
        // An old shared artifact lease does not keep the catalog locked.
        f.set_reference(&key, &new_id);
        let new = store.open_build(&key).unwrap();
        assert_eq!(new.artifact_id(), &new_id);
        assert_eq!(new.manifest().raw().builder.version, "2");
        assert_eq!(old.artifact_id(), &f.id);
        assert_eq!(old.manifest().raw().builder.version, "1");
        old.verify_all().unwrap();
        let old_lock = writable(&f.object().join("lease.lock"));
        let new_lock = writable(&new_object.join("lease.lock"));
        assert!(matches!(old_lock.try_lock(), Err(TryLockError::WouldBlock)));
        assert!(matches!(new_lock.try_lock(), Err(TryLockError::WouldBlock)));
        drop(old);
        old_lock.try_lock().unwrap();
        assert!(matches!(new_lock.try_lock(), Err(TryLockError::WouldBlock)));
        drop(new);
        new_lock.try_lock().unwrap();
    }

    #[test]
    fn references_are_bounded_strict_and_do_not_create_missing_files() {
        let f = Fixture::new();
        let key = f.key();
        f.set_reference(&key, &f.id);
        let path = f.reference_path(&key);
        let store = f.store();
        for raw in [
            "{}".to_owned(),
            format!(r#" ["{}"]"#, f.id.as_str()),
            format!("{{\"artifact_id\":\"{}\",\"other\":true}}", f.id.as_str()),
            format!(
                "{{\"artifact_id\":\"{}\",\"artifact_id\":\"{}\"}}",
                f.id.as_str(),
                f.id.as_str()
            ),
            "{\"artifact_id\":\"../escape\"}".to_owned(),
            "{\"artifact_id\":1}".to_owned(),
            "null".to_owned(),
            "not JSON".to_owned(),
        ] {
            fs::write(&path, raw).unwrap();
            assert!(matches!(
                store.open_build(&key),
                Err(StoreError::InvalidReference)
            ));
            writable(&f.root.join("catalog.lock")).try_lock().unwrap();
        }
        for raw in [Vec::new(), vec![b' '; MAX_REFERENCE_BYTES as usize + 1]] {
            fs::write(&path, raw).unwrap();
            assert!(matches!(
                store.open_build(&key),
                Err(StoreError::ReferenceBounds)
            ));
        }
        let mut exact =
            serde_json::to_vec(&serde_json::json!({"artifact_id":f.id.as_str()})).unwrap();
        exact.resize(MAX_REFERENCE_BYTES as usize, b' ');
        fs::write(&path, exact).unwrap();
        assert!(store.open_build(&key).is_ok());
        fs::remove_file(&path).unwrap();
        assert!(matches!(store.open_build(&key), Err(StoreError::Io(_))));
        assert!(!path.exists());
    }

    #[test]
    fn build_resolution_checks_key_and_releases_locks_after_failure() {
        let f = Fixture::new();
        let key = f.key();
        let wrong = BuildKey::parse(&"2".repeat(64)).unwrap();
        f.set_reference(&wrong, &f.id);
        let store = f.store();
        assert!(matches!(
            store.open_build(&wrong),
            Err(StoreError::BuildKeyMismatch)
        ));
        assert!(store.open_artifact(&f.id).is_ok());
        writable(&f.object().join("lease.lock")).try_lock().unwrap();
        f.set_reference(&key, &f.id);
        let catalog = writable(&f.root.join("catalog.lock"));
        catalog.try_lock().unwrap();
        assert!(matches!(store.open_build(&key), Err(StoreError::Busy)));
        catalog.unlock().unwrap();
        drop(catalog);
        let lease = writable(&f.object().join("lease.lock"));
        lease.try_lock().unwrap();
        assert!(matches!(store.open_build(&key), Err(StoreError::Busy)));
        writable(&f.root.join("catalog.lock")).try_lock().unwrap();
        lease.unlock().unwrap();
        drop(lease);
        assert!(store.open_build(&key).is_ok());
        for invalid in [
            "../a",
            "",
            &"A".repeat(64),
            &"g".repeat(64),
            &"a".repeat(63),
            &"a".repeat(65),
        ] {
            assert!(matches!(
                BuildKey::parse(invalid),
                Err(StoreError::InvalidBuildKey)
            ));
        }
    }

    #[test]
    fn reference_directory_and_leaf_do_not_follow_symlinks_or_open_special_files() {
        for directory in [false, true] {
            let f = Fixture::new();
            let key = f.key();
            f.set_reference(&key, &f.id);
            let path = if directory {
                f.root.join("refs")
            } else {
                f.reference_path(&key)
            };
            let target = f.root.join("moved-reference");
            fs::rename(&path, &target).unwrap();
            symlink(&target, &path).unwrap();
            assert!(f.store().open_build(&key).is_err());
        }
        for fifo in [false, true] {
            let f = Fixture::new();
            let key = f.key();
            f.set_reference(&key, &f.id);
            let path = f.reference_path(&key);
            fs::remove_file(&path).unwrap();
            if fifo {
                use std::os::unix::ffi::OsStrExt;
                let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
                // SAFETY: path remains NUL-terminated and live for mkfifo.
                assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
            } else {
                fs::create_dir(&path).unwrap();
            }
            assert!(matches!(
                f.store().open_build(&key),
                Err(StoreError::NotRegular)
            ));
            writable(&f.root.join("catalog.lock")).try_lock().unwrap();
        }
    }
}
