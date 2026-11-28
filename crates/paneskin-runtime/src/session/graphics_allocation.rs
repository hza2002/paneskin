//! Controlled byte-path integration, not a real terminal/display test.

use super::{GraphicsAdmission, TerminalAttempt, TerminalWriter, output};
use crate::{
    assets::{
        store::ArtifactId,
        worker::{AccessError, AssetData, AssetWorker, BudgetedFrame, FrameRequest, RequestTag},
    },
    graphics::{
        EncodedRequest, Encoder, HeaderCheckedPng, Image, ImageId, ImageKind, PlacementId,
        Transport,
        input::ReplyStream,
        pending::{Completion, Ledger, Observation, Outcome, Request, RequestToken},
    },
};
use polling::{Events, Poller};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{Read, Write},
    num::NonZeroU32,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) struct CacheFixture(pub(super) PathBuf);
impl Drop for CacheFixture {
    fn drop(&mut self) {
        for entry in fs::read_dir(self.0.join("objects")).unwrap() {
            let lease = File::open(entry.unwrap().path().join("lease.lock")).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match lease.try_lock() {
                    Ok(()) => break,
                    Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    error => panic!("worker lease did not close: {error:?}"),
                }
            }
        }
        fs::remove_dir_all(&self.0).unwrap();
    }
}

pub(super) fn cached_frame() -> (CacheFixture, AssetWorker, BudgetedFrame) {
    let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "paneskin-allocation-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&root).unwrap();
    let manifest = include_bytes!("../../../../tests/fixtures/assets/valid.json");
    let id = ArtifactId::parse(&format!("{:x}", Sha256::digest(manifest))).unwrap();
    let object = root.join("objects").join(id.as_str());
    fs::create_dir_all(&object).unwrap();
    File::create(root.join("catalog.lock")).unwrap();
    File::create(object.join("lease.lock")).unwrap();
    fs::write(object.join("manifest.json"), manifest).unwrap();
    fs::write(
        object.join("frames.bin"),
        include_bytes!("../../../../tests/fixtures/cache/frames.bin"),
    )
    .unwrap();
    let poller = Arc::new(Poller::new().unwrap());
    let worker = AssetWorker::spawn(root.clone(), id, poller.clone()).unwrap();
    let mut events = Events::new();
    let wait = |events: &mut Events| {
        poller
            .wait(events, Some(Duration::from_millis(10)))
            .unwrap();
        events.clear();
    };
    let receive = |events: &mut Events| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match worker.try_next() {
                Ok(Some(completion)) => return completion.result.unwrap(),
                Ok(None) | Err(AccessError::Busy) if Instant::now() < deadline => wait(events),
                other => panic!("missing cache completion: {other:?}"),
            }
        }
    };
    let submit = |request: crate::assets::worker::Request, events: &mut Events| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match worker.try_submit(request) {
                Ok(()) => return,
                Err(AccessError::Busy) if Instant::now() < deadline => wait(events),
                other => panic!("asset submission failed: {other:?}"),
            }
        }
    };
    let tag = RequestTag {
        generation: 1,
        sequence: 1,
        layer: 0,
    };
    submit(
        crate::assets::worker::Request::Open { tag, source: 0 },
        &mut events,
    );
    let AssetData::Metadata(metadata) = receive(&mut events) else {
        panic!("expected metadata")
    };
    let request = FrameRequest {
        verification: crate::assets::worker::FrameVerification::Header,
        tag: RequestTag { sequence: 2, ..tag },
        source: 0,
        spec: metadata.manifest().frame(0).unwrap(),
    };
    submit(request.into(), &mut events);
    let AssetData::Frame(frame) = receive(&mut events) else {
        panic!("expected PNG")
    };
    (CacheFixture(root), worker, frame)
}

fn send(
    writer: &mut TerminalWriter,
    host: &mut UnixStream,
    peer: &mut UnixStream,
    queue: &mut VecDeque<u8>,
    request: EncodedRequest,
    token: RequestToken,
) {
    let application: Vec<u8> = queue.iter().copied().collect();
    let expected = [application.as_slice(), request.transaction().bytes()].concat();
    writer.graphics.submit(request, token).unwrap();
    let mut observed = Vec::new();
    while writer.needs_write(queue, GraphicsAdmission::Open) {
        match writer.write_once(
            queue,
            GraphicsAdmission::Open, // This synthetic peer owns the entire byte stream; not a live region lease.
            |bytes| host.write(&bytes[..bytes.len().min(7)]),
            |bytes| observed.extend_from_slice(bytes),
        ) {
            TerminalAttempt::Application(result) => result.unwrap(),
            TerminalAttempt::Graphics(output::Outcome::Sent(operation)) => {
                assert_eq!(operation.token, token);
                assert!(!operation.stale);
            }
            TerminalAttempt::Graphics(output::Outcome::Pending) => {}
            other => panic!("unexpected write outcome: {}", other.result().is_ok()),
        }
    }
    let mut actual = vec![0; expected.len()];
    peer.read_exact(&mut actual).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(
        observed, application,
        "graphics must not enter application observation"
    );
}

#[test]
fn cached_upload_replies_cross_the_writer_and_input_path_before_adoption() {
    for barrier_arrives in [true, false] {
        let (fixture, worker, frame) = cached_frame();
        let encoder = Encoder::new(Transport::Direct, 256 * 1024).unwrap();
        let png = HeaderCheckedPng::new(frame.bytes()).unwrap();
        let allocation = encoder.allocate(NonZeroU32::new(77).unwrap(), png).unwrap();
        let nonce = ImageId::new(100).unwrap();
        let token = RequestToken {
            generation: 1,
            sequence: 1,
        };
        let mut ledger = Ledger::default();
        ledger
            .begin(
                Request {
                    token,
                    action: Some(allocation.expected_reply()),
                    requires_positive_ack: allocation.requires_positive_ack(),
                    nonce,
                    deadline: Duration::from_secs(1),
                },
                Duration::ZERO,
            )
            .unwrap();
        let (mut host, mut peer) = UnixStream::pair().unwrap();
        for socket in [&host, &peer] {
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
        }
        let mut writer = TerminalWriter::default();
        let mut queue = VecDeque::from(b"application first".to_vec());
        send(
            &mut writer,
            &mut host,
            &mut peer,
            &mut queue,
            allocation,
            token,
        );
        send(
            &mut writer,
            &mut host,
            &mut peer,
            &mut queue,
            encoder.query(nonce, png).unwrap(),
            token,
        );
        assert!(
            ledger.is_pending(),
            "a completed write is not an acknowledgment"
        );

        const ACTION: &[u8] = b"\x1b_Gi=9,I=77;OK\x1b\\";
        const BARRIER: &[u8] = b"\x1b_Gi=100;OK\x1b\\";
        let paste = [b"\x1b[200~".as_slice(), ACTION, BARRIER, b"\x1b[201~"].concat();
        let incoming = [
            b"typed ".as_slice(),
            &paste,
            ACTION,
            if barrier_arrives { BARRIER } else { b"" },
            b" tail",
        ]
        .concat();
        peer.write_all(&incoming).unwrap();
        let mut received = vec![0; incoming.len()];
        host.read_exact(&mut received).unwrap();
        let mut stream = ReplyStream::default();
        let mut forwarded = Vec::new();
        let mut completed = Vec::<Completion>::new();
        for byte in received {
            stream.advance(
                &[byte],
                Duration::ZERO,
                ledger.is_pending(),
                |reply| {
                    let Ok(reply) = reply else {
                        ledger.invalidate_evidence();
                        return false;
                    };
                    match ledger.observe(reply, Duration::ZERO) {
                        Observation::Forward => false,
                        Observation::Consumed { completion, .. } => {
                            completed.extend(completion);
                            true
                        }
                    }
                },
                |bytes| forwarded.extend_from_slice(bytes),
            );
        }
        stream.flush(|bytes| forwarded.extend_from_slice(bytes));
        if !barrier_arrives {
            completed.extend(ledger.expire(Duration::from_secs(1)));
        }
        assert_eq!(forwarded, [b"typed ".as_slice(), &paste, b" tail"].concat());
        assert_eq!(completed.len(), 1);
        let completion = completed[0];
        assert_eq!(completion.token, token);
        assert_eq!(completion.assigned, Some(ImageId::new(9).unwrap()));
        assert_eq!(
            completion.outcome,
            if barrier_arrives {
                Outcome::PositiveAction
            } else {
                Outcome::TimedOut
            }
        );
        if barrier_arrives {
            // The synthetic peer exclusively assigns ID 9. A real Session
            // must also check its application/terminal ownership registry.
            let mut image = Image::from_uploaded(
                completion.assigned.unwrap(),
                PlacementId::new(1).unwrap(),
                png.size(),
                ImageKind::Animated,
            );
            assert_eq!(image.allocated_frames(), 1);
            assert!(!image.is_placed());
            assert!(image.stage_initial(&encoder, png).is_err());
            let next = image.stage_frame(&encoder, png).unwrap();
            assert_eq!(image.allocated_frames(), 2);
            image.cancel_unsent(next.ticket()).unwrap();
            assert_eq!(image.allocated_frames(), 1);
        }
        // Timeout deliberately retains the reported ID for caller cleanup; it
        // does not promote the upload to usable playback or claim deletion.
        drop(frame);
        assert_eq!(worker.reserved_bytes(), 0);
        drop(worker);
        drop(fixture);
    }
}
