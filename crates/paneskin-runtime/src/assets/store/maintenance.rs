//! Explicit, conservative orphan collection. Never called by a session.
//!
//! All syntactically valid build references and active leases are retained.
//! This is not LRU eviction or enforcement of a disk-space guarantee. The catalog
//! is held exclusively during bounded metadata scanning and deletion; new readers
//! may return Busy, while already leased readers keep working. No pack is hashed.

use std::collections::HashSet;
use std::fs::{File, TryLockError};
use std::io;

use rustix::fs::{AtFlags, Dir, Mode, openat, unlinkat};

use super::{
    ArtifactId, BuildKey, BuildReference, CacheStore, MAX_REFERENCE_BYTES, StoreError, dir_flags,
    open_lease, read_bounded, regular_leaf,
};

const MAX_ENTRIES: usize = 100_000;
const MAX_DELETIONS: usize = 128;
const LEAVES: [&str; 3] = ["frames.bin", "manifest.json", "lease.lock"];

#[derive(Debug, Default, serde::Serialize)]
pub struct CollectionReport {
    pub deleted_objects: usize,
    /// Logical bytes unlinked, not measured physical space reclaimed.
    pub unlinked_bytes: u64,
    pub retained_referenced: usize,
    pub retained_leased: usize,
    pub retained_unrecognized: usize,
    pub deferred_objects: usize,
    pub failed_objects: usize,
    /// Deletion is not transactional. Inspect this even when the call returns Ok.
    pub first_failure: Option<String>,
    pub durability_confirmed: bool,
}

impl CacheStore {
    /// Remove at most 128 unreferenced, unleased, recognized objects. Invalid refs
    /// or an oversized listing abort before any deletion. Unexpected object
    /// contents are retained. A partial unlink/fsync failure is reported without
    /// rollback claims; the next invocation may require manual cache inspection.
    pub fn collect_unreferenced(&self) -> Result<CollectionReport, StoreError> {
        self.collect_with(|directory, name, flags| {
            unlinkat(directory, name, flags).map_err(io::Error::from)
        })
    }

    fn collect_with(
        &self,
        mut remove: impl FnMut(&File, &str, AtFlags) -> io::Result<()>,
    ) -> Result<CollectionReport, StoreError> {
        let catalog = regular_leaf(&self.root, "catalog.lock")?;
        catalog.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => StoreError::Busy,
            TryLockError::Error(error) => StoreError::Io(error),
        })?;
        let refs = directory(&self.root, "refs")?;
        let objects = directory(&self.root, "objects")?;
        let mut retained = HashSet::new();
        for name in names(&refs, MAX_ENTRIES)? {
            let key = name
                .strip_suffix(".json")
                .ok_or(StoreError::InvalidReference)?;
            // Python stages a ref before taking catalog EX. An interrupted
            // writer can leave that same private name behind. Never open it.
            if let Some(id) = key.strip_prefix('.')
                && id.len() == 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                continue;
            }
            BuildKey::parse(key).map_err(|_| StoreError::InvalidReference)?;
            let file = regular_leaf(&refs, &name)?;
            let bytes = read_bounded(&file, MAX_REFERENCE_BYTES, StoreError::ReferenceBounds)?;
            let reference: BuildReference =
                serde_json::from_slice(&bytes).map_err(|_| StoreError::InvalidReference)?;
            let id = ArtifactId::parse(&reference.artifact_id)
                .map_err(|_| StoreError::InvalidReference)?;
            retained.insert(id.as_str().to_owned());
        }
        // Complete both bounded inventories before any mutation.
        let candidates = names(&objects, MAX_ENTRIES)?;
        let mut report = CollectionReport {
            durability_confirmed: true,
            ..Default::default()
        };
        let mut attempts = 0;
        for id in candidates {
            if retained.contains(&id) {
                report.retained_referenced += 1;
                continue;
            }
            if ArtifactId::parse(&id).is_err() {
                report.retained_unrecognized += 1;
                continue;
            }
            if attempts >= MAX_DELETIONS {
                report.deferred_objects += 1;
                continue;
            }
            let prepared = (|| {
                let object = directory(&objects, &id)?;
                let mut expected = LEAVES.map(str::to_owned).to_vec();
                expected.sort();
                if names(&object, LEAVES.len())? != expected {
                    return Err(StoreError::NotRegular);
                }
                let lease = open_lease(&object)?;
                match lease.try_lock() {
                    Ok(()) => {}
                    Err(TryLockError::WouldBlock) => return Err(StoreError::Busy),
                    Err(TryLockError::Error(error)) => return Err(StoreError::Io(error)),
                }
                // Validate every leaf before the first unlink; never recurse.
                let lengths = [
                    regular_leaf(&object, "frames.bin")?.metadata()?.len(),
                    regular_leaf(&object, "manifest.json")?.metadata()?.len(),
                    lease.metadata()?.len(),
                ];
                let total = lengths
                    .iter()
                    .try_fold(report.unlinked_bytes, |sum, n| sum.checked_add(*n));
                if total.is_none() {
                    return Err(StoreError::Io(io::Error::other(
                        "collection byte count overflow",
                    )));
                }
                Ok((object, lease, lengths))
            })();
            let (object, _lease, lengths) = match prepared {
                Ok(value) => value,
                Err(StoreError::Busy) => {
                    report.retained_leased += 1;
                    continue;
                }
                Err(error) => {
                    report.retained_unrecognized += 1;
                    failure(&mut report, &id, &error);
                    continue;
                }
            };
            attempts += 1;
            let result = (|| {
                for (name, length) in LEAVES.into_iter().zip(lengths) {
                    remove(&object, name, AtFlags::empty())?;
                    report.unlinked_bytes += length;
                }
                object.sync_all()?;
                remove(&objects, &id, AtFlags::REMOVEDIR)?;
                report.deleted_objects += 1;
                Ok::<_, io::Error>(())
            })();
            if let Err(error) = result {
                failure(&mut report, &id, &error);
                // Even a failed batch can have removed some leaves.
                report.durability_confirmed = false;
            }
        }
        if let Err(error) = objects.sync_all() {
            report.durability_confirmed = false;
            report
                .first_failure
                .get_or_insert_with(|| format!("objects directory sync: {error}"));
        }
        Ok(report)
    }
}

fn failure(report: &mut CollectionReport, id: &str, error: &dyn std::fmt::Display) {
    report.failed_objects += 1;
    report
        .first_failure
        .get_or_insert_with(|| format!("artifact {id}: {error}"));
}

fn directory(parent: &File, name: &str) -> Result<File, StoreError> {
    Ok(File::from(
        openat(parent, name, dir_flags(), Mode::empty()).map_err(io::Error::from)?,
    ))
}

fn names(directory: &File, limit: usize) -> Result<Vec<String>, StoreError> {
    let entries = Dir::read_from(directory).map_err(io::Error::from)?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io::Error::from)?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        if names.len() == limit {
            return Err(StoreError::Io(io::Error::other(
                "cache directory exceeds entry limit",
            )));
        }
        names.push(
            std::str::from_utf8(name)
                .map_err(|_| StoreError::Io(io::Error::other("cache entry is not UTF-8")))?
                .to_owned(),
        );
    }
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        os::unix::fs::symlink,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);
    const MANIFEST: &[u8] = include_bytes!("../../../../../tests/fixtures/assets/valid.json");
    const PACK: &[u8] = include_bytes!("../../../../../tests/fixtures/cache/frames.bin");
    struct Fixture {
        root: PathBuf,
        id: ArtifactId,
    }
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "paneskin-collection-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            fs::create_dir(root.join("refs")).unwrap();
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
        fn reference(&self) -> PathBuf {
            self.root
                .join("refs")
                .join(format!("{}.json", "0".repeat(64)))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn preserves_refs_and_leases_then_collects_only_orphans() {
        let f = Fixture::new();
        let store = f.store();
        fs::write(
            f.reference(),
            serde_json::to_vec(&serde_json::json!({"artifact_id": f.id.as_str()})).unwrap(),
        )
        .unwrap();
        let report = store.collect_unreferenced().unwrap();
        assert_eq!(report.retained_referenced, 1);
        assert_eq!(report.deleted_objects, 0);
        fs::remove_file(f.reference()).unwrap();
        let pack = store.open_artifact(&f.id).unwrap();
        let report = store.collect_unreferenced().unwrap();
        assert_eq!(report.retained_leased, 1);
        assert_eq!(report.deleted_objects, 0);
        pack.verify_all().unwrap();
        drop(pack);
        let report = store.collect_unreferenced().unwrap();
        assert_eq!(report.deleted_objects, 1);
        assert_eq!(report.unlinked_bytes, (MANIFEST.len() + PACK.len()) as u64);
        assert!(report.durability_confirmed && report.first_failure.is_none());
        assert!(!f.object().exists());
        assert_eq!(store.collect_unreferenced().unwrap().deleted_objects, 0);
    }

    #[test]
    fn ignores_unpublished_python_references_only() {
        let f = Fixture::new();
        let refs = f.root.join("refs");
        let temporary = refs.join(format!(".{}.json", "a".repeat(32)));
        fs::write(&temporary, b"{").unwrap();
        let unknown = refs.join(".broken.json");
        fs::write(&unknown, b"{").unwrap();
        assert!(matches!(
            f.store().collect_unreferenced(),
            Err(StoreError::InvalidReference)
        ));
        fs::remove_file(unknown).unwrap();
        let report = f.store().collect_unreferenced().unwrap();
        assert_eq!(report.deleted_objects, 1);
        assert!(temporary.is_file());
    }

    #[test]
    fn bad_reference_or_catalog_contention_never_deletes() {
        let f = Fixture::new();
        let store = f.store();
        fs::write(f.reference(), b"{}").unwrap();
        assert!(matches!(
            store.collect_unreferenced(),
            Err(StoreError::InvalidReference)
        ));
        assert_eq!(fs::read(f.object().join("frames.bin")).unwrap(), PACK);
        fs::remove_file(f.reference()).unwrap();
        let catalog = File::open(f.root.join("catalog.lock")).unwrap();
        catalog.try_lock_shared().unwrap();
        assert!(matches!(
            store.collect_unreferenced(),
            Err(StoreError::Busy)
        ));
        assert_eq!(fs::read(f.object().join("frames.bin")).unwrap(), PACK);
    }

    #[test]
    fn unknown_contents_and_symlinks_are_not_followed_or_deleted() {
        for name in ["frames.bin", "lease.lock", "unexpected"] {
            let f = Fixture::new();
            let leaf = f.object().join(name);
            if leaf.exists() {
                fs::remove_file(&leaf).unwrap();
            }
            let outside = f.root.join("outside");
            fs::write(&outside, b"keep").unwrap();
            symlink(&outside, &leaf).unwrap();
            let report = f.store().collect_unreferenced().unwrap();
            assert_eq!(report.deleted_objects, 0);
            assert_eq!(report.retained_unrecognized, 1);
            assert_eq!(fs::read(outside).unwrap(), b"keep");
            assert!(f.object().join("manifest.json").exists());
        }
        let f = Fixture::new();
        let outside = f.root.join("outside");
        fs::write(&outside, b"keep").unwrap();
        symlink(&outside, f.reference()).unwrap();
        assert!(f.store().collect_unreferenced().is_err());
        assert!(f.object().join("frames.bin").exists());
    }

    #[test]
    fn partial_deletion_reports_progress_and_releases_locks() {
        let f = Fixture::new();
        let mut calls = 0;
        let report = f
            .store()
            .collect_with(|dir, name, flags| {
                calls += 1;
                if calls == 2 {
                    return Err(io::Error::other("injected unlink failure"));
                }
                unlinkat(dir, name, flags).map_err(io::Error::from)
            })
            .unwrap();
        assert_eq!(report.deleted_objects, 0);
        assert_eq!(report.unlinked_bytes, PACK.len() as u64);
        assert_eq!(report.failed_objects, 1);
        assert!(!report.durability_confirmed);
        assert!(
            report
                .first_failure
                .unwrap()
                .contains("injected unlink failure")
        );
        assert!(!f.object().join("frames.bin").exists());
        assert!(f.object().join("manifest.json").exists());
        File::open(f.root.join("catalog.lock"))
            .unwrap()
            .try_lock()
            .unwrap();
        File::open(f.object().join("lease.lock"))
            .unwrap()
            .try_lock()
            .unwrap();
    }
    #[test]
    fn fifo_is_rejected_without_waiting_and_bounded_listing_fails_closed() {
        use std::os::unix::ffi::OsStrExt;
        let f = Fixture::new();
        let path = f.object().join("frames.bin");
        fs::remove_file(&path).unwrap();
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: a live NUL-terminated private fixture path, no retained pointer.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let report = f.store().collect_unreferenced().unwrap();
        assert_eq!(report.retained_unrecognized, 1);
        assert_eq!(report.deleted_objects, 0);
        assert!(f.object().join("manifest.json").exists());
        let object = File::open(f.object()).unwrap();
        assert!(names(&object, 2).is_err());
        assert_eq!(names(&object, 3).unwrap().len(), 3);
    }

    #[test]
    fn deletion_batch_is_bounded_and_repeatable() {
        let f = Fixture::new();
        fs::remove_dir_all(f.object()).unwrap();
        for index in 0..=MAX_DELETIONS {
            let object = f.root.join("objects").join(format!("{index:064x}"));
            fs::create_dir(&object).unwrap();
            for name in LEAVES {
                fs::write(object.join(name), []).unwrap();
            }
        }
        let report = f.store().collect_unreferenced().unwrap();
        assert_eq!(report.deleted_objects, MAX_DELETIONS);
        assert_eq!(report.deferred_objects, 1);
        assert_eq!(f.store().collect_unreferenced().unwrap().deleted_objects, 1);
    }
}
