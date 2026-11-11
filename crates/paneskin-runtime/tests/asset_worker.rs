#![cfg(all(unix, feature = "graphics-lab"))]

use paneskin_runtime::assets::{
    AssetError, FrameSpec,
    store::{ArtifactId, BuildKey, CacheStore, StoreError},
    worker::{AccessError, AssetWorker, Completion, FrameRequest, RequestTag, WorkerError},
};
use polling::{Events, Poller};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::FileExt,
    path::PathBuf,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const PACK: &[u8] = include_bytes!("../../../tests/fixtures/cache/frames.bin");
const RED: &[u8] = include_bytes!("../../../tests/fixtures/graphics/red.png");
const GREEN: &[u8] = include_bytes!("../../../tests/fixtures/graphics/green.png");
const MANIFEST: &[u8] = include_bytes!("../../../tests/fixtures/assets/valid.json");
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    id: ArtifactId,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "paneskin-worker-integration-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let digest = Sha256::digest(MANIFEST);
        let id = ArtifactId::parse(
            &digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        )
        .unwrap();
        let object = root.join("objects").join(id.as_str());
        fs::create_dir_all(&object).unwrap();
        File::create(root.join("catalog.lock")).unwrap();
        File::create(object.join("lease.lock")).unwrap();
        fs::write(object.join("manifest.json"), MANIFEST).unwrap();
        fs::write(object.join("frames.bin"), PACK).unwrap();
        Self { root, id }
    }
    fn object(&self) -> PathBuf {
        self.root.join("objects").join(self.id.as_str())
    }
    fn worker(&self) -> AssetWorker {
        AssetWorker::spawn(
            self.root.clone(),
            self.id.clone(),
            Arc::new(Poller::new().unwrap()),
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Worker Drop is deliberately nonjoining. Wait only in test cleanup before
        // removing an object whose worker may still be releasing its lease.
        let lease = File::open(self.object().join("lease.lock")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match lease.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(1))
                }
                error => panic!("test worker retained lease: {error:?}"),
            }
        }
        fs::remove_dir_all(&self.root).unwrap();
    }
}
fn request(layer: u8, sequence: u64, green: bool) -> FrameRequest {
    let bytes = if green { GREEN } else { RED };
    FrameRequest {
        tag: RequestTag {
            generation: 1,
            sequence,
            layer,
        },
        spec: FrameSpec {
            offset: if green { RED.len() as u64 } else { 0 },
            length: bytes.len() as u64,
            sha256: Sha256::digest(bytes).into(),
            width: 16,
            height: 16,
        },
    }
}
fn submit(worker: &AssetWorker, request: FrameRequest) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match worker.try_submit(request) {
            Ok(()) => return,
            Err(AccessError::Busy) if Instant::now() < deadline => thread::yield_now(),
            result => panic!("submission failed: {result:?}"),
        }
    }
}
fn completion(worker: &AssetWorker) -> Completion {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match worker.try_next() {
            Ok(Some(value)) => return value,
            Ok(None) | Err(AccessError::Busy) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1))
            }
            _ => panic!("worker did not produce a completion before deadline"),
        }
    }
}

#[test]
fn missing_cache_reports_async_error_without_creating_files() {
    let fixture = Fixture::new();
    let missing = fixture.root.join("missing");
    let worker = AssetWorker::spawn(
        missing.clone(),
        fixture.id.clone(),
        Arc::new(Poller::new().unwrap()),
    )
    .unwrap();
    assert!(!missing.exists());
    submit(&worker, request(0, 1, false));
    assert!(matches!(
        completion(&worker).result,
        Err(WorkerError::Store(StoreError::Io(_)))
    ));
    assert!(!missing.exists());
    drop(worker);
}

#[test]
fn real_worker_preserves_bytes_and_isolates_corrupt_frames() {
    let fixture = Fixture::new();
    let worker = fixture.worker();
    submit(&worker, request(0, 1, false));
    let first = completion(&worker).result.unwrap();
    assert_eq!(first.bytes(), RED);
    assert_eq!(first.dimensions(), (16, 16));
    assert_eq!(worker.reserved_bytes(), RED.len());
    let file = OpenOptions::new()
        .write(true)
        .open(fixture.object().join("frames.bin"))
        .unwrap();
    file.write_all_at(&[0], 0).unwrap();
    submit(&worker, request(0, 2, false));
    assert!(matches!(
        completion(&worker).result,
        Err(WorkerError::Asset(AssetError::HashMismatch))
    ));
    submit(&worker, request(1, 1, true));
    let second = completion(&worker).result.unwrap();
    assert_eq!(second.bytes(), GREEN);
    assert_eq!(first.bytes(), RED);
    assert_eq!(worker.reserved_bytes(), RED.len() + GREEN.len());
    drop(first);
    drop(second);
    assert_eq!(worker.reserved_bytes(), 0);
    drop(worker);
}

#[test]
fn rust_shared_lease_excludes_python_flock_without_holding_catalog() {
    let fixture = Fixture::new();
    let store = CacheStore::open(&fixture.root).unwrap();
    let pack = store.open_artifact(&fixture.id).unwrap();
    assert_eq!(pack.manifest().pack_bytes(), PACK.len() as u64);
    // Python uses the explicit prebuild/GC side of the intended lock contract.
    let probe = |path: PathBuf| {
        let result = Command::new("python3")
            .args([
                "-c",
                r#"
import fcntl, sys
with open(sys.argv[1], 'rb') as lock:
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print('busy')
    else:
        print('available')
"#,
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(result.status.success(), "Python lock probe failed");
        String::from_utf8(result.stdout).unwrap()
    };
    assert_eq!(probe(fixture.object().join("lease.lock")), "busy\n");
    assert_eq!(probe(fixture.root.join("catalog.lock")), "available\n");
    drop(pack);
    assert_eq!(probe(fixture.object().join("lease.lock")), "available\n");
}

#[test]
fn completion_wakes_a_reactor_without_application_events_in_both_orders() {
    for before_wait in [false, true] {
        let fixture = Fixture::new();
        let poller = Arc::new(Poller::new().unwrap());
        let worker =
            AssetWorker::spawn(fixture.root.clone(), fixture.id.clone(), poller.clone()).unwrap();
        let mut ready_frame = None;
        if before_wait {
            submit(&worker, request(0, 1, false));
            ready_frame = Some(completion(&worker).result.unwrap());
        }
        let (waiting, entered) = mpsc::channel();
        let (finished, observed) = mpsc::channel();
        let waiter_poller = poller.clone();
        let waiter = thread::spawn(move || {
            let mut events = Events::new();
            waiting.send(()).unwrap();
            let result = waiter_poller.wait(&mut events, None);
            finished.send(result).unwrap();
        });
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        if !before_wait {
            submit(&worker, request(0, 1, false));
        }
        // No fd was registered and wait has no timeout. Only notify can wake it.
        let returned = observed.recv_timeout(Duration::from_secs(5));
        if returned.is_err() {
            poller.notify().unwrap(); // unblock test cleanup even on regression
        }
        waiter.join().unwrap();
        returned
            .expect("completed asset did not notify the reactor")
            .unwrap();
        let frame = ready_frame.unwrap_or_else(|| completion(&worker).result.unwrap());
        assert_eq!(frame.bytes(), RED);
        drop(frame);
        drop(worker);
    }
}

fn publish_ref(fixture: &Fixture, artifact: &str) -> BuildKey {
    let value: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
    let key = BuildKey::parse(value["build_key"].as_str().unwrap()).unwrap();
    let refs = fixture.root.join("refs");
    fs::create_dir_all(&refs).unwrap();
    let catalog = File::open(fixture.root.join("catalog.lock")).unwrap();
    catalog.try_lock().unwrap();
    let temporary = refs.join("pending");
    fs::write(
        &temporary,
        serde_json::to_vec(&serde_json::json!({"artifact_id": artifact})).unwrap(),
    )
    .unwrap();
    fs::rename(temporary, refs.join(format!("{}.json", key.as_str()))).unwrap();
    // A concurrent Python probe can inherit this open file description between
    // fork and exec. Closing only our descriptor need not release its flock.
    catalog.unlock().unwrap();
    key
}

#[test]
fn reference_worker_pins_first_open_and_does_not_follow_later_publication() {
    let fixture = Fixture::new();
    let key = publish_ref(&fixture, fixture.id.as_str());
    let worker = AssetWorker::spawn(
        fixture.root.clone(),
        key.clone(),
        Arc::new(Poller::new().unwrap()),
    )
    .unwrap();
    submit(&worker, request(0, 1, false));
    assert_eq!(completion(&worker).result.unwrap().bytes(), RED);
    let lease = File::open(fixture.object().join("lease.lock")).unwrap();
    assert!(matches!(
        lease.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    // Publish a dangling reference under the cooperative catalog lock. The
    // established reader remains pinned; a new reader must reject that ref.
    publish_ref(&fixture, &"f".repeat(64));
    submit(&worker, request(0, 2, true));
    assert_eq!(completion(&worker).result.unwrap().bytes(), GREEN);
    let new_worker =
        AssetWorker::spawn(fixture.root.clone(), key, Arc::new(Poller::new().unwrap())).unwrap();
    submit(&new_worker, request(0, 1, false));
    assert!(matches!(
        completion(&new_worker).result,
        Err(WorkerError::Store(StoreError::Io(_)))
    ));
}

#[test]
fn reference_worker_opens_lazily_and_can_retry_catalog_contention() {
    let fixture = Fixture::new();
    let value: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
    let key = BuildKey::parse(value["build_key"].as_str().unwrap()).unwrap();
    let worker =
        AssetWorker::spawn(fixture.root.clone(), key, Arc::new(Poller::new().unwrap())).unwrap();
    submit(&worker, request(0, 1, false));
    assert!(matches!(
        completion(&worker).result,
        Err(WorkerError::Store(StoreError::Io(_)))
    ));
    assert!(!fixture.root.join("refs").exists());
    publish_ref(&fixture, fixture.id.as_str());
    let catalog = File::open(fixture.root.join("catalog.lock")).unwrap();
    catalog.try_lock().unwrap();
    submit(&worker, request(0, 2, false));
    assert!(matches!(
        completion(&worker).result,
        Err(WorkerError::Store(StoreError::Busy))
    ));
    // Model a concurrent fork retaining the lock's open file description. The
    // retry must work while that duplicate is still live, not after a timing wait.
    let inherited_catalog = catalog.try_clone().unwrap();
    catalog.unlock().unwrap();
    drop(catalog);
    submit(&worker, request(0, 3, false));
    assert_eq!(completion(&worker).result.unwrap().bytes(), RED);
    drop(inherited_catalog);
}
