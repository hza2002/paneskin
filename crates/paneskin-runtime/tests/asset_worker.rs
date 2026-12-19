#![cfg(all(unix, feature = "graphics-lab"))]

use paneskin_runtime::assets::{
    AssetError, FrameSpec,
    store::{ArtifactId, BuildKey, CacheStore, StoreError},
    worker::{
        AccessError, AssetData, AssetSource, AssetWorker, BudgetedFrame, Completion, FrameRequest,
        Metadata, Request, RequestTag, WorkerError,
    },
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
    fn add_object(&self, manifest: &[u8], pack: &[u8]) -> ArtifactId {
        let id = ArtifactId::parse(&format!("{:x}", Sha256::digest(manifest))).unwrap();
        let object = self.root.join("objects").join(id.as_str());
        fs::create_dir(&object).unwrap();
        File::create(object.join("lease.lock")).unwrap();
        fs::write(object.join("manifest.json"), manifest).unwrap();
        fs::write(object.join("frames.bin"), pack).unwrap();
        id
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Worker Drop is deliberately nonjoining. Wait only in test cleanup before
        // removing an object whose worker may still be releasing its lease.
        for object in fs::read_dir(self.root.join("objects")).unwrap() {
            wait_unleased(object.unwrap().path().join("lease.lock"));
        }
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn wait_unleased(path: PathBuf) {
    let lease = File::open(path).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match lease.try_lock() {
            Ok(()) => {
                lease.unlock().unwrap();
                break;
            }
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1))
            }
            error => panic!("test worker retained lease: {error:?}"),
        }
    }
}
fn request(layer: u8, sequence: u64, green: bool) -> FrameRequest {
    let bytes = if green { GREEN } else { RED };
    FrameRequest {
        verification: paneskin_runtime::assets::worker::FrameVerification::Header,
        source: 0,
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
fn submit(worker: &AssetWorker, request: impl Into<Request>) {
    let request = request.into();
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

fn frame(completion: Completion) -> BudgetedFrame {
    match completion.result.unwrap() {
        AssetData::Frame(frame) => frame,
        other => panic!("expected frame, got {other:?}"),
    }
}
fn metadata(completion: Completion) -> Metadata {
    match completion.result.unwrap() {
        AssetData::Metadata(metadata) => metadata,
        other => panic!("expected metadata, got {other:?}"),
    }
}

fn tag(sequence: u64) -> RequestTag {
    RequestTag {
        generation: 1,
        sequence,
        layer: 0,
    }
}

fn notified_completion(worker: &AssetWorker, poller: &Poller) -> Completion {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(
            Instant::now() < deadline,
            "asset notification did not complete"
        );
        match worker.try_next() {
            Ok(Some(completion)) => return completion,
            Ok(None) | Err(AccessError::Busy) => {}
            error => panic!("asset completion failed: {error:?}"),
        }
        // No descriptors are registered. A normal completion can return zero
        // events; the caller must still drain results after every wait return.
        let mut events = Events::new();
        poller
            .wait(
                &mut events,
                Some(deadline.saturating_duration_since(Instant::now())),
            )
            .unwrap();
        assert!(events.is_empty());
    }
}

#[test]
fn real_metadata_to_playback_to_frame_uses_one_notified_worker_without_host_commit() {
    use paneskin_runtime::playback::{Clip, Component, Playback};

    let fixture = Fixture::new();
    let poller = Arc::new(Poller::new().unwrap());
    let worker =
        AssetWorker::spawn(fixture.root.clone(), fixture.id.clone(), poller.clone()).unwrap();
    submit(
        &worker,
        Request::Open {
            tag: tag(1),
            source: 0,
        },
    );
    let opened = metadata(notified_completion(&worker, &poller));
    assert_eq!(opened.artifact_id(), &fixture.id);
    assert_eq!(worker.reserved_bytes(), 0);
    let clip = opened.manifest().clip("main").unwrap();
    let durations = clip
        .durations_us
        .iter()
        .map(|&us| Duration::from_micros(us))
        .collect();
    let mut playback = Playback::new(
        vec![Component::new(Some(Clip::new(durations).unwrap()), None).unwrap()],
        Duration::ZERO,
    )
    .unwrap();
    let selected = playback.sample(Duration::from_secs(1)).unwrap();
    assert_eq!(selected.elapsed, Duration::ZERO);
    assert_eq!(selected.frames[0].sample, 0);
    let index = clip.variants[0].frame_blob_indices[selected.frames[0].sample];
    let spec = opened.manifest().frame(index).unwrap();
    submit(
        &worker,
        FrameRequest {
            verification: paneskin_runtime::assets::worker::FrameVerification::Header,
            tag: tag(2),
            spec,
            source: 0,
        },
    );
    let received = frame(notified_completion(&worker, &poller));
    assert_eq!(received.bytes(), RED);
    assert_eq!(received.dimensions(), (16, 16));
    assert_eq!(worker.reserved_bytes(), RED.len());
    // Metadata and verified bytes mean only resource readiness. No writer,
    // ACK or display admission occurred, so playback must remain held.
    assert!(playback.awaiting_commit());
    assert_eq!(
        playback.sample(Duration::from_secs(20)).unwrap().elapsed,
        Duration::ZERO
    );
    drop(received);
    assert_eq!(worker.reserved_bytes(), 0);
}

#[test]
fn metadata_and_subsequent_frames_keep_the_same_first_opened_artifact() {
    let fixture = Fixture::new();
    let key = publish_ref(&fixture, fixture.id.as_str());
    let poller = Arc::new(Poller::new().unwrap());
    let worker = AssetWorker::spawn(fixture.root.clone(), key.clone(), poller.clone()).unwrap();
    submit(
        &worker,
        Request::Open {
            tag: tag(1),
            source: 0,
        },
    );
    let opened = metadata(notified_completion(&worker, &poller));
    let mut alternative: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
    alternative["builder"]["version"] = "2".into();
    let mut broken_pack = PACK.to_vec();
    broken_pack[0] = 0;
    let newer = fixture.add_object(&serde_json::to_vec(&alternative).unwrap(), &broken_pack);
    publish_ref(&fixture, newer.as_str());

    submit(
        &worker,
        Request::Open {
            tag: tag(2),
            source: 0,
        },
    );
    let again = metadata(notified_completion(&worker, &poller));
    assert_eq!(again.artifact_id(), opened.artifact_id());
    assert_eq!(again.artifact_id(), &fixture.id);
    assert!(std::ptr::eq(again.manifest(), opened.manifest()));
    let spec = opened.manifest().frame(0).unwrap();
    submit(
        &worker,
        FrameRequest {
            verification: paneskin_runtime::assets::worker::FrameVerification::Header,
            tag: tag(3),
            spec,
            source: 0,
        },
    );
    assert_eq!(frame(notified_completion(&worker, &poller)).bytes(), RED);

    let new_worker = AssetWorker::spawn(fixture.root.clone(), key, poller.clone()).unwrap();
    submit(
        &new_worker,
        Request::Open {
            tag: tag(1),
            source: 0,
        },
    );
    assert_eq!(
        metadata(notified_completion(&new_worker, &poller)).artifact_id(),
        &newer
    );
    submit(
        &new_worker,
        FrameRequest {
            verification: paneskin_runtime::assets::worker::FrameVerification::Header,
            tag: tag(2),
            spec,
            source: 0,
        },
    );
    assert!(matches!(
        notified_completion(&new_worker, &poller).result,
        Err(WorkerError::Asset(AssetError::HashMismatch))
    ));
}

#[test]
fn failed_metadata_opens_retry_explicitly_without_pinning_or_creating_cache_entries() {
    let fixture = Fixture::new();
    let manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
    let key = BuildKey::parse(manifest["build_key"].as_str().unwrap()).unwrap();
    let worker =
        AssetWorker::spawn(fixture.root.clone(), key, Arc::new(Poller::new().unwrap())).unwrap();
    submit(
        &worker,
        Request::Open {
            tag: tag(1),
            source: 0,
        },
    );
    assert!(matches!(
        completion(&worker).result,
        Err(WorkerError::Store(StoreError::Io(_)))
    ));
    assert!(!fixture.root.join("refs").exists());
    let broken = fixture.add_object(b"{", PACK);
    publish_ref(&fixture, broken.as_str());
    submit(
        &worker,
        Request::Open {
            tag: tag(2),
            source: 0,
        },
    );
    assert!(matches!(
        completion(&worker).result,
        Err(WorkerError::Store(StoreError::Manifest(_)))
    ));
    publish_ref(&fixture, fixture.id.as_str());
    submit(
        &worker,
        Request::Open {
            tag: tag(3),
            source: 0,
        },
    );
    assert_eq!(metadata(completion(&worker)).artifact_id(), &fixture.id);
    assert_eq!(worker.reserved_bytes(), 0);
}

#[test]
fn consumer_metadata_outlives_worker_without_keeping_pack_lease_or_file_ownership() {
    let fixture = Fixture::new();
    let worker = fixture.worker();
    submit(
        &worker,
        Request::Open {
            tag: tag(1),
            source: 0,
        },
    );
    let opened = metadata(completion(&worker));
    drop(worker);
    wait_unleased(fixture.object().join("lease.lock"));
    assert_eq!(opened.artifact_id(), &fixture.id);
    assert_eq!(opened.manifest().pack_bytes(), PACK.len() as u64);
    assert!(opened.manifest().clip("main").is_some());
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
    let first = frame(completion(&worker));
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
    let second = frame(completion(&worker));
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
    for open in [false, true] {
        for before_wait in [false, true] {
            let fixture = Fixture::new();
            let poller = Arc::new(Poller::new().unwrap());
            let worker =
                AssetWorker::spawn(fixture.root.clone(), fixture.id.clone(), poller.clone())
                    .unwrap();
            let request = if open {
                Request::Open {
                    tag: tag(1),
                    source: 0,
                }
            } else {
                request(0, 1, false).into()
            };
            let mut ready = None;
            if before_wait {
                submit(&worker, request);
                ready = Some(completion(&worker));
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
                submit(&worker, request);
            }
            // No fd was registered and wait has no timeout. Only notify can wake it.
            let returned = observed.recv_timeout(Duration::from_secs(5));
            if returned.is_err() {
                poller.notify().unwrap();
            }
            waiter.join().unwrap();
            returned
                .expect("completed asset did not notify the reactor")
                .unwrap();
            // An early Busy hint is not proof of publication. Keep driving the
            // reactor/state predicate instead of switching to a polling loop.
            let completed = ready.unwrap_or_else(|| notified_completion(&worker, &poller));
            match completed.result.unwrap() {
                AssetData::Metadata(metadata) if open => {
                    assert_eq!(metadata.artifact_id(), &fixture.id)
                }
                AssetData::Frame(frame) if !open => assert_eq!(frame.bytes(), RED),
                other => panic!("unexpected completion kind: {other:?}"),
            }
            drop(worker);
        }
    }
}

fn publish_ref(fixture: &Fixture, artifact: &str) -> BuildKey {
    publish_with_inheritance(fixture, artifact, 0).0
}

fn publish_with_inheritance(
    fixture: &Fixture,
    artifact: &str,
    copies: usize,
) -> (BuildKey, Vec<File>) {
    let value: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
    let key = BuildKey::parse(value["build_key"].as_str().unwrap()).unwrap();
    let refs = fixture.root.join("refs");
    fs::create_dir_all(&refs).unwrap();
    let catalog = File::open(fixture.root.join("catalog.lock")).unwrap();
    catalog.try_lock().unwrap();
    let inherited = (0..copies).map(|_| catalog.try_clone().unwrap()).collect();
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
    (key, inherited)
}

const SOURCE_STAMP: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn selection_worker(fixture: &Fixture) -> AssetWorker {
    AssetWorker::spawn(
        fixture.root.clone(),
        AssetSource::Selection {
            name: "test".into(),
            source_stamp: SOURCE_STAMP.into(),
            profiles: vec!["full".into(), "compact".into()],
        },
        Arc::new(Poller::new().unwrap()),
    )
    .unwrap()
}

fn write_selection(fixture: &Fixture, full: &BuildKey, compact: &BuildKey) {
    let themes = fixture.root.join("themes");
    fs::create_dir(&themes).unwrap();
    fs::write(
        themes.join("test.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "source_stamp": SOURCE_STAMP,
            "toolchain_fingerprint": SOURCE_STAMP,
            "profiles": {
                "full": full.as_str(),
                "compact": compact.as_str(),
                "unused": "0".repeat(64),
            }
        }))
        .unwrap(),
    )
    .unwrap();
}

fn publish_profile(fixture: &Fixture, key: &BuildKey, id: &ArtifactId) {
    let refs = fixture.root.join("refs");
    let catalog = File::open(fixture.root.join("catalog.lock")).unwrap();
    catalog.try_lock().unwrap();
    let temp = refs.join("next-profile");
    fs::write(
        &temp,
        serde_json::to_vec(&serde_json::json!({"artifact_id": id.as_str()})).unwrap(),
    )
    .unwrap();
    fs::rename(temp, refs.join(format!("{}.json", key.as_str()))).unwrap();
    catalog.unlock().unwrap();
}

#[test]
fn selected_profiles_keep_original_artifacts_and_share_frame_budget() {
    let fixture = Fixture::new();
    let full = publish_ref(&fixture, fixture.id.as_str());
    let compact = BuildKey::parse(&"b".repeat(64)).unwrap();
    let mut manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
    manifest["build_key"] = compact.as_str().into();
    let compact_id = fixture.add_object(&serde_json::to_vec(&manifest).unwrap(), PACK);
    publish_profile(&fixture, &compact, &compact_id);
    write_selection(&fixture, &full, &compact);

    let worker = selection_worker(&fixture);
    assert_eq!(
        worker.try_submit(Request::Open {
            tag: tag(1),
            source: 2
        }),
        Err(AccessError::InvalidSource)
    );
    submit(
        &worker,
        Request::Open {
            tag: tag(1),
            source: 0,
        },
    );
    let full = metadata(completion(&worker));
    assert_eq!(full.artifact_id(), &fixture.id);
    assert_eq!(full.source(), 0);

    manifest["builder"]["version"] = "2".into();
    let replaced_id = fixture.add_object(&serde_json::to_vec(&manifest).unwrap(), PACK);
    publish_profile(&fixture, &compact, &replaced_id);
    let resized = RequestTag {
        generation: 2,
        ..tag(1)
    };
    submit(
        &worker,
        Request::Open {
            tag: resized,
            source: 1,
        },
    );
    let compact = metadata(completion(&worker));
    assert_eq!(compact.artifact_id(), &compact_id);
    assert_eq!(compact.source(), 1);

    let mut frames = Vec::new();
    for profile in [full, compact] {
        submit(
            &worker,
            FrameRequest {
                verification: paneskin_runtime::assets::worker::FrameVerification::Header,
                tag: RequestTag {
                    layer: profile.source() + 1,
                    ..resized
                },
                source: profile.source(),
                spec: profile.manifest().frame(0).unwrap(),
            },
        );
        frames.push(frame(completion(&worker)));
    }
    assert!(frames.iter().all(|frame| frame.bytes() == RED));
    assert_eq!(worker.reserved_bytes(), 2 * RED.len());
    drop(frames);
    assert_eq!(worker.reserved_bytes(), 0);
}

#[test]
fn bound_selection_cannot_downgrade_to_a_legacy_record() {
    let fixture = Fixture::new();
    let full = publish_ref(&fixture, fixture.id.as_str());
    let compact = BuildKey::parse(&"b".repeat(64)).unwrap();
    write_selection(&fixture, &full, &compact);
    let worker = AssetWorker::spawn(
        fixture.root.clone(),
        AssetSource::BoundSelection {
            name: "test".into(),
            source_stamp: SOURCE_STAMP.into(),
            profiles: vec!["full".into()],
        },
        Arc::new(Poller::new().unwrap()),
    )
    .unwrap();
    submit(
        &worker,
        Request::Open {
            tag: tag(1),
            source: 0,
        },
    );
    assert!(matches!(
        completion(&worker).result,
        Err(WorkerError::Store(StoreError::SelectionSource))
    ));
}

#[test]
fn broken_profile_is_fixed_for_session_without_disabling_other_profile() {
    let fixture = Fixture::new();
    let full = publish_ref(&fixture, fixture.id.as_str());
    let compact = BuildKey::parse(&"b".repeat(64)).unwrap();
    write_selection(&fixture, &full, &compact);
    let worker = selection_worker(&fixture);

    submit(
        &worker,
        Request::Open {
            tag: tag(1),
            source: 1,
        },
    );
    let Err(WorkerError::Profile(first)) = completion(&worker).result else {
        panic!("missing compact ref must be reported as a profile-local error");
    };
    submit(
        &worker,
        Request::Open {
            tag: tag(2),
            source: 0,
        },
    );
    assert_eq!(metadata(completion(&worker)).artifact_id(), &fixture.id);

    let mut manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
    manifest["build_key"] = compact.as_str().into();
    let compact_id = fixture.add_object(&serde_json::to_vec(&manifest).unwrap(), PACK);
    publish_profile(&fixture, &compact, &compact_id);
    submit(
        &worker,
        Request::Open {
            tag: tag(3),
            source: 1,
        },
    );
    let Err(WorkerError::Profile(again)) = completion(&worker).result else {
        panic!("existing worker must keep its selected profile failure");
    };
    assert!(Arc::ptr_eq(&first, &again));
    let next = selection_worker(&fixture);
    submit(
        &next,
        Request::Open {
            tag: tag(1),
            source: 1,
        },
    );
    assert_eq!(metadata(completion(&next)).artifact_id(), &compact_id);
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
    assert_eq!(frame(completion(&worker)).bytes(), RED);
    let lease = File::open(fixture.object().join("lease.lock")).unwrap();
    assert!(matches!(
        lease.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    // Publish a dangling reference under the cooperative catalog lock. The
    // established reader remains pinned; a new reader must reject that ref.
    publish_ref(&fixture, &"f".repeat(64));
    submit(&worker, request(0, 2, true));
    assert_eq!(frame(completion(&worker)).bytes(), GREEN);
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
    assert_eq!(frame(completion(&worker)).bytes(), RED);
    drop(inherited_catalog);
}

fn damaged_lease(bytes: u64, aliases: u8) -> Fixture {
    let fixture = Fixture::new();
    let lease = fixture.object().join("lease.lock");
    File::create(&lease).unwrap().set_len(bytes).unwrap();
    for i in 0..aliases {
        fs::hard_link(&lease, fixture.root.join(format!("alias-{i}"))).unwrap();
    }
    fs::create_dir(fixture.root.join("refs")).unwrap();
    fixture
}

#[test]
fn lease_shape_controls_reader_admission() {
    for bytes in [0, 1, 4096] {
        for aliases in 0..=2 {
            let fixture = damaged_lease(bytes, aliases);
            let store = CacheStore::open(&fixture.root).unwrap();
            assert_eq!(
                store.open_artifact(&fixture.id).is_ok(),
                bytes == 0 && aliases == 0,
                "bytes={bytes}, aliases={aliases}"
            );
        }
    }
}

#[test]
fn collector_retains_objects_with_untrusted_leases() {
    for bytes in [0, 1, 4096] {
        for aliases in 0..=2 {
            let fixture = damaged_lease(bytes, aliases);
            let store = CacheStore::open(&fixture.root).unwrap();
            let report = store.collect_unreferenced().unwrap();
            let invalid = bytes != 0 || aliases != 0;
            assert_eq!(report.retained_unrecognized, usize::from(invalid));
            assert_eq!(report.deleted_objects, usize::from(!invalid));
            assert_eq!(fixture.object().exists(), invalid);
        }
    }
}

#[test]
fn only_private_reference_names_are_ignored_during_collection() {
    for digits in [31, 32, 33] {
        for alphabet in ['a', '0', 'A', 'g'] {
            let fixture = Fixture::new();
            let refs = fixture.root.join("refs");
            fs::create_dir(&refs).unwrap();
            let name = format!(".{}.json", alphabet.to_string().repeat(digits));
            let temporary = refs.join(&name);
            fs::write(&temporary, b"{").unwrap();
            let store = CacheStore::open(&fixture.root).unwrap();
            let result = store.collect_unreferenced();
            if digits == 32 && matches!(alphabet, 'a' | '0') {
                assert_eq!(result.unwrap().deleted_objects, 1, "{name}");
            } else {
                assert!(
                    matches!(result, Err(StoreError::InvalidReference)),
                    "{name}"
                );
                assert!(fixture.object().is_dir());
            }
            assert_eq!(fs::read(temporary).unwrap(), b"{");
        }
    }
}

#[test]
fn a_resolvable_legacy_profile_cannot_establish_its_binding() {
    for swapped in [false, true] {
        let fixture = Fixture::new();
        let full = publish_ref(&fixture, fixture.id.as_str());
        let compact = BuildKey::parse(&"b".repeat(64)).unwrap();
        let mut manifest: serde_json::Value = serde_json::from_slice(MANIFEST).unwrap();
        manifest["build_key"] = compact.as_str().into();
        let compact_id = fixture.add_object(&serde_json::to_vec(&manifest).unwrap(), PACK);
        publish_profile(&fixture, &compact, &compact_id);
        if swapped {
            write_selection(&fixture, &compact, &full);
        } else {
            write_selection(&fixture, &full, &compact);
        }
        for source in [0, 1] {
            let worker = AssetWorker::spawn(
                fixture.root.clone(),
                AssetSource::BoundSelection {
                    name: "test".into(),
                    source_stamp: SOURCE_STAMP.into(),
                    profiles: vec!["full".into(), "compact".into()],
                },
                Arc::new(Poller::new().unwrap()),
            )
            .unwrap();
            submit(
                &worker,
                Request::Open {
                    tag: tag(1),
                    source,
                },
            );
            assert!(
                matches!(
                    completion(&worker).result,
                    Err(WorkerError::Store(StoreError::SelectionSource))
                ),
                "swapped={swapped}, source={source}"
            );
        }
    }
}

#[test]
fn reference_publication_releases_lock_even_with_inherited_descriptors() {
    for copies in [0, 1, 2, 8] {
        let fixture = Fixture::new();
        let (key, inherited) = publish_with_inheritance(&fixture, fixture.id.as_str(), copies);
        let store = CacheStore::open(&fixture.root).unwrap();
        store
            .open_build(&key)
            .unwrap_or_else(|error| panic!("copies={copies}: {error:?}"));
        drop(inherited);
    }
}
