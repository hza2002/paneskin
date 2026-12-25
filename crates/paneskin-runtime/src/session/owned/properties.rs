use super::*;

#[test]
fn duplicate_capture_failures_do_not_evict_placement_history() {
    for count in [1, 2, HISTORY_CAPACITY, 4 * HISTORY_CAPACITY] {
        let mut summary = OwnedSummary::default();
        let placed = (1, "tmux_placement_submitted", None);
        summary.history.push(placed);
        for index in 0..count {
            summary.history.push((
                index as u64 + 2,
                "tmux_initial_blank_rejected",
                Some("pane_capture_rejected"),
            ));
        }
        assert_eq!(summary.transitions().next(), Some(placed), "count={count}");
        assert_eq!(summary.transitions_dropped(), 0);
    }
}

#[test]
fn final_reply_does_not_consume_shell_input() {
    use std::io::{Read, Write};
    use std::os::{fd::AsRawFd, unix::net::UnixStream};
    for image in [1, 255, u32::MAX] {
        let reply = format!("\x1b_Gi={image};OK\x1b\\");
        for suffix in [b"x".as_slice(), b"\x1b[A", b"cmd\n", b"\x00\xff\\"] {
            let (mut host, mut peer) = UnixStream::pair().unwrap();
            host.set_nonblocking(true).unwrap();
            peer.write_all(&[reply.as_bytes(), suffix].concat())
                .unwrap();
            let mut bytes = [0; 128];
            let count = read_reply_chunk(host.as_raw_fd(), &mut bytes).unwrap();
            assert_eq!(&bytes[..count], reply.as_bytes());
            host.read_exact(&mut bytes[..suffix.len()]).unwrap();
            assert_eq!(&bytes[..suffix.len()], suffix);
        }
    }
}

pub(super) fn idle_owner() -> Owned {
    Owned::with_worker(
        OwnedThemeChoice::Random(Vec::new()),
        Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 800,
            ws_ypixel: 480,
        },
        Some((10, 20)),
        0x5000_0010,
        std::sync::Arc::new(super::super::Poller::new().unwrap()),
        false,
    )
}

pub(super) fn largest_inline_frame(transport: Transport) -> usize {
    let limit = output::MAX_TRANSACTION_BYTES;
    let mut lower = PROBE_PNG.len();
    let mut upper = limit;
    while lower + 1 < upper {
        let mid = lower.midpoint(upper);
        if Encoder::inline_frame_fits(mid as u64, transport, limit, 0) {
            lower = mid;
        } else {
            upper = mid;
        }
    }
    lower
}

#[test]
fn direct_tiers_must_fit_an_inline_frame_and_its_query_together() {
    use crate::assets::manifest::Manifest;

    let lower = largest_inline_frame(Transport::Direct);
    let encoder = Encoder::new(Transport::Direct, output::MAX_TRANSACTION_BYTES).unwrap();
    let nonce = ImageId::new(u32::MAX).unwrap();
    let probe = HeaderCheckedPng::new(PROBE_PNG).unwrap();
    // Only the header and wire size matter to the encoder. The worker
    // authenticates real frames before they can be submitted.
    let mut bytes = PROBE_PNG.to_vec();
    bytes.resize(lower, 0);
    let mut image = Image::from_uploaded(
        ImageId::new(u32::MAX - 1).unwrap(),
        PlacementId::new(1).unwrap(),
        probe.size(),
        ImageKind::Animated,
    );
    let (_, frame) = image
        .stage_frame(&encoder, HeaderCheckedPng::new(&bytes).unwrap())
        .unwrap()
        .into_request();
    assert!(matches!(
        frame.with_barrier(&encoder, nonce, probe),
        Err(crate::graphics::Error::TransactionTooLarge)
    ));
    for (file_route, length, expected) in [
        (false, lower, 8),
        (true, lower, 16),
        (false, PROBE_PNG.len(), 16),
    ] {
        let mut manifest: Manifest = serde_json::from_slice(include_bytes!(
            "../../../../../tests/fixtures/assets/valid.json"
        ))
        .unwrap();
        let mut fallback = manifest.blobs[0].clone();
        let mut tier = manifest.clips[0].variants[0].clone();
        manifest.blobs[1].length = length as u64;
        fallback.offset = manifest.blobs[1].offset + length as u64;
        fallback.width = 8;
        fallback.sha256 = "0".repeat(64);
        manifest.pack.bytes = fallback.offset + fallback.length;
        manifest.blobs.push(fallback);
        tier.width = 8;
        tier.id = "fallback".into();
        tier.frame_blob_indices.fill(2);
        manifest.clips[0].variants.push(tier);
        let mut owned = idle_owner();
        let rate = FrameRate::new(60, 1).unwrap();
        owned.media = OwnedMedia::AnimationTrial {
            intro: "main".into(),
            idle: "main".into(),
            intro_rate: rate,
            idle_rate: rate,
        };
        owned.metadata = Some(Metadata::from_test_manifest(
            Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap(),
            Some(std::path::Path::new("/pack").into()),
        ));
        owned.direct_files = file_route;
        let region = CellRegion {
            row: 0,
            column: 0,
            width: 20,
            height: 8,
        };
        assert_eq!(owned.select_tier(region).unwrap().spec.width, expected);
        assert_eq!(owned.resolution_limited_by_transport, expected == 8);
    }
}

#[test]
fn raster_spans_match_flat_samples_across_tiers_without_per_sample_storage() {
    use crate::assets::manifest::Manifest;

    let mut capacities = None;
    for samples in [1, 8192] {
        let mut manifest: Manifest = serde_json::from_slice(include_bytes!(
            "../../../../../tests/fixtures/assets/valid.json"
        ))
        .unwrap();
        // Deliberately store actions out of playback order.
        manifest.clips = [
            ("intro", samples),
            ("idle-action-z", 3),
            ("idle", samples + 1),
            ("idle-action", 2),
        ]
        .map(|(name, len)| {
            let mut clip = manifest.clips[0].clone();
            clip.id = name.into();
            clip.durations_us = vec![16_667; len];
            clip.variants = ["first", "second"]
                .into_iter()
                .enumerate()
                .map(|(i, id)| {
                    let mut variant = clip.variants[0].clone();
                    variant.id = id.into();
                    variant.frame_blob_indices = (0..len).map(|j| ((i + j) % 2) as u32).collect();
                    variant
                })
                .collect();
            clip
        })
        .into();
        let mut owned = idle_owner();
        owned.metadata = Some(Metadata::from_test_manifest(
            Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap(),
            None,
        ));
        let rate = FrameRate::new(60, 1).unwrap();
        owned.media = OwnedMedia::AnimationTrial {
            intro: "intro".into(),
            idle: "idle".into(),
            intro_rate: rate,
            idle_rate: rate,
        };
        for (tier, id) in ["first", "second"].into_iter().enumerate() {
            owned.variants = vec![id.into()];
            owned
                .select_tier(CellRegion {
                    row: 0,
                    column: 0,
                    width: 20,
                    height: 8,
                })
                .unwrap();
            let animation = owned.animation.as_ref().unwrap();
            let storage = (
                animation.intro.spans.capacity(),
                animation.idle.spans.capacity(),
            );
            assert_eq!(*capacities.get_or_insert(storage), storage);
            assert_eq!(animation.intro.spans.len(), 1);
            assert_eq!(animation.idle.spans.len(), 3);
            for (phase, clips) in [(Phase::Intro, &[0][..]), (Phase::Idle, &[2, 3, 1][..])] {
                let mut sample = 0;
                for &clip in clips {
                    for &index in &manifest.clips[clip].variants[tier].frame_blob_indices {
                        assert_eq!(
                            animation.reference(phase, sample),
                            Some(FrameRef { source: 0, index })
                        );
                        sample += 1;
                    }
                }
                assert_eq!(animation.reference(phase, sample), None);
            }
        }
    }
}

pub(super) fn main_clip_fixture() -> (Metadata, FrameRate) {
    use crate::assets::manifest::Manifest;

    let manifest = Manifest::parse(include_bytes!(
        "../../../../../tests/fixtures/assets/valid.json"
    ))
    .unwrap();
    let fps = &manifest.clip("main").unwrap().native_fps;
    let rate = FrameRate::new(fps.num, fps.den).unwrap();
    (Metadata::from_test_manifest(manifest, None), rate)
}

#[test]
fn unavailable_rate_pauses_before_the_first_frame_and_warns_only_once() {
    let (metadata, rate) = main_clip_fixture();
    let fps = &metadata.manifest().clip("main").unwrap().native_fps;
    let slower = FrameRate::new(fps.num, fps.den * 2).unwrap();
    let area = CellRegion {
        row: 0,
        column: 0,
        width: 20,
        height: 8,
    };
    for terminal in [None, Some(slower), Some(rate)] {
        for host in [None, Some(slower), Some(rate)] {
            let mut owned = idle_owner();
            owned.metadata = Some(metadata.clone());
            owned.media = OwnedMedia::Animated {
                intro: "main".into(),
                idle: "main".into(),
                intro_rate: rate,
                idle_rate: rate,
                terminal_ceiling: terminal,
                host_ceiling: host,
            };
            let admitted = terminal == Some(rate) && host == Some(rate);
            for _ in 0..2 {
                assert_eq!(owned.select_tier(area).is_some(), admitted);
                assert_eq!(owned.animation.is_some(), admitted);
                assert_eq!(
                    owned
                        .diagnostics
                        .iter()
                        .filter(|&&warning| warning == SessionDiagnostic::AnimationRateUnavailable)
                        .count(),
                    usize::from(!admitted),
                    "{terminal:?} {host:?}"
                );
            }
        }
    }
}

#[test]
fn failed_child_without_candidate_never_blames_graphics() {
    for loaded in [false, true] {
        for (attempts, invalid) in (0..4).flat_map(|n| [(n, false), (n, true)]) {
            let mut owned = idle_owner();
            owned.summary.metadata_loaded = loaded;
            if invalid {
                owned.disabled = false;
                owned.load = Load::Done;
                owned.committed(b"\x1b[99999m");
                owned.tick(
                    &mut TerminalWriter::default(),
                    &TerminalObservation::new(24, 80),
                    true,
                );
            }
            for _ in 0..attempts {
                owned.authority_transition("candidate_absent", Some("primary_screen"));
            }
            let (warnings, summary) = owned.finish_session(false);
            assert!(warnings.is_empty(), "{warnings:?}");
            assert!(
                summary
                    .transitions()
                    .all(|(_, state, _)| state != "unavailable")
            );
        }
    }
}

pub(super) fn test_overlays() -> [Option<Overlay>; 2] {
    ["badge", "title"].map(|clip| {
        Some(Overlay {
            config: OwnedOverlay {
                clip: clip.into(),
                title_columns: (clip == "title").then_some(13),
                native_title: None,
            },
            frame: None,
            requested: None,
            failed: false,
            image: None,
            area: None,
            retry_after: None,
            withdraw: false,
        })
    })
}

#[test]
fn unplaced_overlays_release_their_image_before_child_redefinition() {
    use crate::session::graphics_allocation::cached_frame;
    let encoder = Encoder::new(Transport::Direct, CAPACITY).unwrap();
    let png = HeaderCheckedPng::new(PROBE_PNG).unwrap();
    let initial = b"\x1b[?1049h\x1b[?2026l\x1b[2J\x1b[3;5H";
    let redefine = b"\x1b_Ga=t,i=7,s=1,v=1,t=d,f=24;AAAA\x1b\\";
    for layer in OverlayId::ALL {
        for replies in 0..=2 {
            let (_fixture, _worker, frame) = cached_frame();
            let mut owned = idle_owner();
            owned.disabled = false;
            owned.load = Load::Done;
            owned.overlays = test_overlays();
            owned.overlays[layer.index()].as_mut().unwrap().frame = Some(frame);
            let mut view = TerminalObservation::new(24, 80);
            view.advance_unlimited(initial);
            owned.committed(initial);
            let mut writer = TerminalWriter::default();
            let nonce = owned.next_nonce().unwrap();
            let number = NonZeroU32::new(nonce.get()).unwrap();
            let request = encoder
                .allocate(number, png)
                .unwrap()
                .with_barrier(&encoder, nonce, png)
                .unwrap();
            assert!(owned.start(
                &mut writer,
                Step::OverlayAllocate(layer),
                request,
                None,
                nonce
            ));
            let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
            else {
                panic!("incomplete allocation")
            };
            owned.written(op);
            let mut input = super::super::VecDeque::new();
            let answers = [
                format!("\x1b_Gi=7,I={number};OK\x1b\\"),
                format!("\x1b_Gi={number};OK\x1b\\"),
            ];
            for reply in &answers[..replies] {
                owned.route_input(reply.as_bytes(), &mut input, &writer, owned.began.elapsed());
            }
            owned.tick(&mut writer, &view, false);
            owned.app_bytes(b"x", &view, &mut writer);
            assert!(!owned.hold_application(), "ordinary text must pass");
            owned.committed(b"x");
            view.advance_unlimited(b"x");
            owned.app_bytes(redefine, &view, &mut writer);
            assert!(owned.hold_application(), "{layer:?}, replies={replies}");
            if replies == 0 {
                // No assignment arrived. Release the child at timeout
                // without inventing an image to remove.
                owned.began -= REPLY_TIME;
            } else if replies == 1 {
                owned.route_input(
                    answers[1].as_bytes(),
                    &mut input,
                    &writer,
                    owned.began.elapsed(),
                );
            }
            owned.tick(&mut writer, &view, false);
            if replies != 0 {
                assert!(owned.hold_application());
                let output::Outcome::Sent(op) = writer.graphics.write_once(
                    |bytes| {
                        assert!(bytes.starts_with(b"\x1b_Ga=d,d=I,i=7,"));
                        Ok(bytes.len())
                    },
                    |_| {},
                ) else {
                    panic!("missing overlay deletion")
                };
                owned.written(op);
                let fence = format!("\x1b_Gi={};OK\x1b\\", owned.nonce);
                owned.route_input(fence.as_bytes(), &mut input, &writer, owned.began.elapsed());
                owned.tick(&mut writer, &view, false);
            }
            assert!(!owned.hold_application() && !owned.has_cleanup());
            assert_eq!(owned.batch.remaining(), redefine.len());
            assert!(input.is_empty());
            let (warnings, _) = owned.finish_session(false);
            assert_eq!(
                warnings.contains(&SessionDiagnostic::GraphicsCleanupUncertain),
                replies == 0,
                "an unanswered allocation may still own a terminal resource"
            );
        }
    }
}

#[test]
fn hero_allocation_cannot_adopt_an_overlay_id() {
    for layer in OverlayId::ALL {
        let mut owned = idle_owner();
        owned.disabled = false;
        owned.art_dimensions = Some((16, 16));
        owned.overlays = test_overlays();
        let id = ImageId::new(17).unwrap();
        owned.overlays[layer.index()].as_mut().unwrap().image = Some(Image::from_uploaded(
            id,
            PlacementId::new(owned.nonce_floor).unwrap(),
            PixelSize::new(16, 16).unwrap(),
            ImageKind::Static,
        ));
        let token = RequestToken {
            generation: 1,
            sequence: 2,
        };
        owned.finish(
            Active {
                step: Step::Allocate,
                token,
                ticket: None,
                sent: true,
                timeout_drain: TimeoutDrain::Eligible,
                completion: None,
            },
            Completion {
                token,
                outcome: Outcome::PositiveAction,
                assigned: Some(id),
            },
        );
        assert!(owned.image.is_none());
        assert!(!owned.summary.allocation_acknowledged);
        assert_eq!(
            owned.resource_mut(Step::OverlayPlace(layer)).unwrap().id(),
            id
        );
        assert!(
            owned
                .diagnostics
                .contains(&SessionDiagnostic::GraphicsCleanupUncertain)
        );
    }
}

#[test]
fn a_rejected_overlay_reports_the_failed_layer_even_when_the_hero_succeeded() {
    let encoder = Encoder::new(Transport::Direct, CAPACITY).unwrap();
    for layer in OverlayId::ALL {
        for step in [Step::OverlayAllocate(layer), Step::OverlayPlace(layer)] {
            let mut owned = idle_owner();
            owned.disabled = false;
            owned.ever_placed = true;
            owned.diagnostics.clear();
            owned.overlays = test_overlays();
            let mut ticket = None;
            if matches!(step, Step::OverlayPlace(_)) {
                let mut image = Image::from_uploaded(
                    ImageId::new(7).unwrap(),
                    PlacementId::new(owned.nonce_floor).unwrap(),
                    PixelSize::new(16, 16).unwrap(),
                    ImageKind::Static,
                );
                ticket = Some(
                    image
                        .stage_owned_overlay(&encoder, (1, 1), (2, 2), (1, 1))
                        .unwrap()
                        .into_request()
                        .0,
                );
                owned.overlays[layer.index()].as_mut().unwrap().image = Some(image);
            }
            let token = RequestToken {
                generation: DIRECT_GENERATION,
                sequence: 1,
            };
            owned.finish(
                Active {
                    step,
                    token,
                    ticket,
                    sent: true,
                    timeout_drain: TimeoutDrain::Eligible,
                    completion: None,
                },
                Completion {
                    token,
                    outcome: Outcome::Rejected,
                    assigned: None,
                },
            );
            assert!(!owned.disabled);
            for id in OverlayId::ALL {
                assert_eq!(
                    owned.overlays[id.index()].as_ref().unwrap().failed,
                    layer == id
                );
            }
            assert_eq!(owned.diagnostics, [SessionDiagnostic::OverlayUnavailable]);
            for _ in 0..HISTORY_CAPACITY {
                owned.transition("placement_acknowledged", None);
            }
            let failure = match step {
                Step::OverlayAllocate(_) => OverlayFailure::Allocation(Outcome::Rejected),
                Step::OverlayPlace(_) => OverlayFailure::Placement(Outcome::Rejected),
                _ => unreachable!(),
            };
            assert_eq!(
                owned.summary.badge_failure,
                (layer == OverlayId::Badge).then_some(failure)
            );
            assert_eq!(
                owned.summary.title_failure,
                (layer == OverlayId::Title).then_some(failure)
            );
        }
    }
}

#[test]
fn rejecting_an_overlay_cannot_disable_other_layers() {
    for id in OverlayId::ALL {
        for (source, length) in [(1, 64), (255, 64), (0, 0), (0, u64::MAX)] {
            let (_fixture, worker, hero) = super::super::graphics_allocation::cached_frame();
            let mut owned = idle_owner();
            owned.worker = Some(worker);
            owned.disabled = false;
            owned.frame = Some(hero);
            owned.overlays = test_overlays();
            owned.load = Load::Submit(AssetRequest::Frame(FrameRequest {
                tag: RequestTag {
                    layer: id.layer(),
                    ..ASSET_TAG
                },
                source,
                verification: crate::assets::worker::FrameVerification::OpaqueOverlay,
                spec: FrameSpec {
                    offset: 0,
                    length,
                    sha256: [0; 32],
                    width: 1,
                    height: 1,
                },
            }));
            owned.load();
            assert!(!owned.disabled, "{id:?}: source={source}, length={length}");
            assert!(owned.frame.is_some());
            assert!(matches!(owned.load, Load::Done));
            for layer in OverlayId::ALL {
                assert_eq!(
                    owned.overlays[layer.index()].as_ref().unwrap().failed,
                    layer == id
                );
            }
            assert_eq!(owned.diagnostics, [SessionDiagnostic::OverlayUnavailable]);
        }
    }
}

#[test]
fn only_completed_wire_commands_can_claim_input() {
    let encoder = Encoder::new(Transport::Direct, 8192).unwrap();
    let png = HeaderCheckedPng::new(PROBE_PNG).unwrap();
    let number = NonZeroU32::new(42).unwrap();
    let action = b"\x1b_Gi=17,I=42;OK\x1b\\";
    for split in 0..=action.len() {
        let mut owned = idle_owner();
        let nonce = owned.next_nonce().unwrap();
        let barrier = format!("\x1b_Gi={};OK\x1b\\", nonce.get());
        let mut writer = TerminalWriter::default();
        let request = encoder.allocate(number, png).unwrap();
        let action_end = request.transaction().bytes().len();
        let request = request.with_barrier(&encoder, nonce, png).unwrap();
        assert!(owned.start(&mut writer, Step::Allocate, request, None, nonce));
        let mut queue = super::super::VecDeque::new();
        let now = owned.began.elapsed();
        let mut feed = |owned: &mut Owned, writer: &TerminalWriter, bytes: &[u8]| {
            owned.route_input(bytes, &mut queue, writer, now);
            queue.drain(..).collect::<Vec<_>>()
        };
        assert!(matches!(
            writer.graphics.write_once(|_| Ok(action_end - 1), |_| {}),
            output::Outcome::Pending
        ));
        let premature = [action.as_slice(), barrier.as_bytes()].concat();
        assert_eq!(feed(&mut owned, &writer, &premature), premature);
        assert!(owned.active.as_ref().unwrap().completion.is_none());
        assert!(matches!(
            writer.graphics.write_once(|_| Ok(1), |_| {}),
            output::Outcome::Pending
        ));
        assert_eq!(
            feed(&mut owned, &writer, barrier.as_bytes()),
            barrier.as_bytes()
        );
        if split > 0 {
            assert!(feed(&mut owned, &writer, &action[..split]).is_empty());
        }
        let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {}) else {
            panic!()
        };
        owned.written(op);
        let rest = [&action[split..], barrier.as_bytes(), b"key"].concat();
        assert_eq!(feed(&mut owned, &writer, &rest), b"key");
        let completion = owned.active.as_ref().unwrap().completion.unwrap();
        assert_eq!(completion.outcome, Outcome::PositiveAction);
        assert_eq!(completion.assigned.unwrap().get(), 17);
    }
}

#[test]
fn application_query_ids_cannot_authorize_deletion_or_its_barrier() {
    let query = |id| format!("\x1b_Gi={id},s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    for (message, outcome) in [
        ("OK", Outcome::BarrierOnly),
        ("ENOENT", Outcome::UnexpectedReply),
    ] {
        let answer = format!("\x1b_Gi=17;{message}\x1b\\");
        for split in 0..=answer.len() {
            let mut owned = idle_owner();
            owned.disabled = true;
            owned.image = Some(Image::from_uploaded(
                ImageId::new(17).unwrap(),
                PlacementId::new(1).unwrap(),
                PixelSize::new(16, 16).unwrap(),
                ImageKind::Static,
            ));
            let next = owned.nonce + 1;
            let mut view = TerminalObservation::new(24, 80);
            view.advance_unlimited(b"\x1b[?2026l");
            for id in [17, next, next + 1, 17, u32::MAX] {
                for byte in query(id).as_bytes().chunks(1) {
                    owned.committed(byte);
                    view.advance_unlimited(byte);
                }
            }
            let mut writer = TerminalWriter::default();
            owned.tick(&mut writer, &view, true);
            assert_eq!(owned.active.as_ref().unwrap().step, Step::Remove);
            let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
            else {
                panic!("incomplete delete")
            };
            owned.written(op);
            let mut queue = super::super::VecDeque::new();
            let now = owned.began.elapsed();
            let expected = format!("key{answer}\x1b_Gi={next};OK\x1b\\{answer}");
            let wire = format!("{expected}\x1b_Gi={};OK\x1b\\x", owned.nonce);
            let (first, rest) = wire.as_bytes().split_at(b"key".len() + split);
            for bytes in [first, rest] {
                owned.route_input(bytes, &mut queue, &writer, now);
            }
            assert_eq!(queue.make_contiguous(), format!("{expected}x").as_bytes());
            assert_eq!(owned.nonce, next + 2);
            assert_eq!(
                owned.active.as_ref().unwrap().completion.unwrap().outcome,
                outcome
            );
        }
    }
}

#[test]
fn untracked_queries_cannot_complete_a_live_probe() {
    let encoder = Encoder::new(Transport::Direct, CAPACITY).unwrap();
    let png = HeaderCheckedPng::new(PROBE_PNG).unwrap();
    let tag = idle_owner().next_nonce().unwrap();
    let id = tag.get();
    let reply = format!("k\x1b_Gi={id};OK\x1b\\\x1b[A");
    for query in [
        format!("\x1b[99999m\x1b_Gi={id},s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\"),
        format!("\x1b_Ga=q,i={id},s=1,v=1,t=d,f=24;AAAA\x1b\\"),
    ] {
        for split in 0..=query.len() {
            let mut owned = idle_owner();
            let mut writer = TerminalWriter::default();
            assert_eq!(owned.next_nonce(), Some(tag));
            let request = encoder.query(tag, png).unwrap();
            assert!(owned.start(&mut writer, Step::Probe, request, None, tag));
            let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
            else {
                panic!("incomplete probe")
            };
            owned.written(op);
            let (left, right) = query.as_bytes().split_at(split);
            owned.committed(left);
            owned.committed(right);
            let mut queue = super::super::VecDeque::new();
            for byte in reply.as_bytes().chunks(1) {
                owned.route_input(byte, &mut queue, &writer, owned.began.elapsed());
            }
            assert_eq!(queue.make_contiguous(), reply.as_bytes(), "split={split}");
            assert!(owned.available_nonce(false).is_none());
            assert!(!owned.summary.query_acknowledged);
        }
    }
}

#[test]
fn a_blocked_frame_cannot_defer_two_ready_application_reads() {
    let mut owned = idle_owner();
    let mut writer = TerminalWriter::default();
    let encoder = Encoder::new(Transport::Direct, CAPACITY).unwrap();
    let png = HeaderCheckedPng::new(PROBE_PNG).unwrap();
    let nonce = owned.available_nonce(true).unwrap();
    let mut image = Image::from_uploaded(
        ImageId::new(17).unwrap(),
        PlacementId::new(1).unwrap(),
        png.size(),
        ImageKind::Animated,
    );
    let (ticket, frame) = image.stage_frame(&encoder, png).unwrap().into_request();
    let request = frame.with_barrier(&encoder, nonce, png).unwrap();
    owned.image = Some(image);
    assert!(owned.start(&mut writer, Step::Frame, request, Some(ticket), nonce));

    assert!(!owned.defer_application_read(&writer, false, true));
    assert!(!owned.defer_application_read(&writer, true, false));
    assert!(owned.defer_application_read(&writer, true, true));
    assert!(matches!(
        writer
            .graphics
            .write_once(|_| Err(std::io::ErrorKind::WouldBlock.into()), |_| {}),
        output::Outcome::Pending
    ));
    assert!(!owned.defer_application_read(&writer, true, true));
    owned.app_bytes(b"app", &TerminalObservation::new(24, 80), &mut writer);
    assert!(!writer.graphics.has_pending());
    assert!(owned.active.is_none());
}

#[test]
fn a_child_probe_during_a_live_frame_reserves_only_the_bare_reply() {
    let mut owned = idle_owner();
    let queried = owned.nonce + 2;
    let probe = |id| format!("\x1b_Gi={id},s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    owned.committed(probe(queried).as_bytes());
    let nonce = owned.available_nonce(true).unwrap();
    assert_eq!(nonce.get(), queried + 1);
    owned.nonce = nonce.get();
    assert_eq!(owned.available_nonce(false).unwrap().get(), nonce.get() + 1);
    let encoder = Encoder::new(Transport::Direct, CAPACITY).unwrap();
    let png = HeaderCheckedPng::new(PROBE_PNG).unwrap();
    let mut image = Image::from_uploaded(
        ImageId::new(17).unwrap(),
        PlacementId::new(1).unwrap(),
        png.size(),
        ImageKind::Animated,
    );
    let (ticket, request) = image.stage_frame(&encoder, png).unwrap().into_request();
    let request = request.with_barrier(&encoder, nonce, png).unwrap();
    owned.image = Some(image);
    let mut writer = TerminalWriter::default();
    assert!(owned.start(&mut writer, Step::Frame, request, Some(ticket), nonce));
    let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {}) else {
        panic!("incomplete frame")
    };
    owned.written(op);
    owned.committed(probe(17).as_bytes());
    owned.committed(probe(nonce.get()).as_bytes());
    let ambiguous = format!("\x1b_Gi=17;OK\x1b\\\x1b_Gi={};OK\x1b\\", nonce.get());
    let wire = format!("\x1b_Gi=17,r=2;OK\x1b\\{ambiguous}");
    let mut queue = super::super::VecDeque::new();
    owned.route_input(wire.as_bytes(), &mut queue, &writer, owned.began.elapsed());
    assert_eq!(queue.make_contiguous(), ambiguous.as_bytes());
    assert!(owned.active.as_ref().unwrap().completion.is_none());
}

#[test]
fn query_exhaustion_releases_input_and_deletes_without_requesting_replies() {
    for exhaust_space in [false, true] {
        let mut owned = idle_owner();
        owned.disabled = false;
        owned.load = Load::Done;
        owned.image = Some(Image::from_uploaded(
            ImageId::new(17).unwrap(),
            PlacementId::new(1).unwrap(),
            PixelSize::new(16, 16).unwrap(),
            ImageKind::Static,
        ));
        if exhaust_space {
            owned.nonce = u32::MAX - 1;
        }
        let mut view = TerminalObservation::new(24, 80);
        view.advance_unlimited(b"\x1b[?2026l");
        for index in 0..crate::observation::MAX_FEED {
            let query = format!(
                "\x1b_Gi={},s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\",
                u32::MAX - index as u32
            );
            owned.committed(query.as_bytes());
            view.advance_unlimited(query.as_bytes());
            if owned.available_nonce(false).is_none() {
                break;
            }
        }
        assert_eq!(owned.trust.application_queries().is_some(), exhaust_space);
        let mut writer = TerminalWriter::default();
        owned.tick(&mut writer, &view, true);
        assert!(owned.disabled && !owned.hold_application());
        assert!(owned.active.is_none());
        assert!(
            owned
                .diagnostics
                .contains(&SessionDiagnostic::GraphicsCleanupUncertain)
        );
        let output::Outcome::Sent(op) = writer.graphics.write_once(
            |bytes| {
                assert_eq!(bytes, b"\x1b_Ga=d,d=I,i=17,q=2\x1b\\");
                Ok(bytes.len())
            },
            |_| {},
        ) else {
            panic!("missing quiet cleanup")
        };
        owned.written(op);
        let mut queue = super::super::VecDeque::new();
        let input = b"key\x1b_Gi=17;OK\x1b\\x";
        owned.route_input(input, &mut queue, &writer, owned.began.elapsed());
        assert_eq!(queue.make_contiguous(), input);
        assert!(!owned.has_cleanup());
    }
}

#[test]
fn expired_upload_requires_a_complete_write_and_a_live_cleanup() {
    let encoder = Encoder::new(Transport::Direct, 8192).unwrap();
    let png = HeaderCheckedPng::new(PROBE_PNG).unwrap();
    for (early, stale, poll_gap) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        for before_cleanup in [true, false] {
            let mut owned = idle_owner();
            let mut writer = TerminalWriter::default();
            let mut queue = super::super::VecDeque::new();
            let mut view = TerminalObservation::new(24, 80);
            view.advance_unlimited(b"\x1b[?2026l");
            let nonce = owned.next_nonce().unwrap();
            let mut image = Image::from_uploaded(
                ImageId::new(17).unwrap(),
                PlacementId::new(1).unwrap(),
                png.size(),
                ImageKind::Animated,
            );
            let (ticket, request) = image.stage_frame(&encoder, png).unwrap().into_request();
            let action_end = request.transaction().bytes().len();
            let request = request.with_barrier(&encoder, nonce, png).unwrap();
            owned.image = Some(image);
            assert!(owned.start(&mut writer, Step::Frame, request, Some(ticket), nonce));
            assert!(matches!(
                writer.graphics.write_once(|_| Ok(1), |_| {}),
                output::Outcome::Pending
            ));
            let ack = b"\x1b_Gi=17,r=2;OK\x1b\\";
            let query = format!("\x1b_Gi={};OK\x1b\\", nonce.get());
            let pair = [ack.as_slice(), query.as_bytes()].concat();
            owned.began -= REPLY_TIME;
            if poll_gap {
                // The terminal became readable after the deadline and
                // before the reactor could retire the pending request.
                let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
                else {
                    panic!()
                };
                owned.written(op);
                owned.route_input(&pair, &mut queue, &writer, owned.began.elapsed());
                assert_eq!(queue.drain(..).collect::<Vec<_>>(), pair);
            } else {
                owned.tick(&mut writer, &view, true);
                assert_eq!(
                    owned.active.as_ref().unwrap().completion.unwrap().outcome,
                    Outcome::TimedOut
                );
                if early {
                    assert!(matches!(
                        writer.graphics.write_once(|_| Ok(action_end - 1), |_| {}),
                        output::Outcome::Pending
                    ));
                    owned.route_input(ack, &mut queue, &writer, owned.began.elapsed());
                    assert_eq!(queue.drain(..).collect::<Vec<_>>(), ack);
                }
                if stale {
                    writer.graphics.revoke(1);
                }
                let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
                else {
                    panic!()
                };
                owned.written(op);
            }
            owned.tick(&mut writer, &view, true);
            assert_eq!(owned.active.as_ref().unwrap().step, Step::Remove);
            let now = owned.began.elapsed();
            if before_cleanup {
                owned.route_input(b"key", &mut queue, &writer, now);
                assert_eq!(queue.drain(..).collect::<Vec<_>>(), b"key");
            } else {
                let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
                else {
                    panic!()
                };
                owned.written(op);
            }
            owned.route_input(&pair, &mut queue, &writer, now);
            assert_eq!(
                queue.drain(..).collect::<Vec<_>>(),
                if early || stale || poll_gap {
                    pair
                } else {
                    vec![]
                }
            );
            assert!(owned.active.as_ref().unwrap().completion.is_none());
            assert_eq!(owned.summary.frame_uploads_acknowledged, 0);
        }
    }
}

#[test]
fn timeout_cannot_reclaim_replies_invalidated_before_cleanup() {
    let encoder = Encoder::new(Transport::Direct, CAPACITY).unwrap();
    let png = HeaderCheckedPng::new(PROBE_PNG).unwrap();
    for step in [Step::Frame, Step::Select] {
        for change in [
            None,
            Some(RevokeReason::ApplicationOutput),
            Some(RevokeReason::ResizeSignal),
        ] {
            let mut owned = idle_owner();
            let mut writer = TerminalWriter::default();
            let mut view = TerminalObservation::new(24, 80);
            view.advance_unlimited(b"\x1b[?2026l");
            let mut image = Image::from_uploaded(
                ImageId::new(17).unwrap(),
                PlacementId::new(1).unwrap(),
                png.size(),
                ImageKind::Animated,
            );
            let frame = image.stage_frame(&encoder, png).unwrap();
            let operation = if step == Step::Select {
                image.complete(frame.ticket(), true).unwrap();
                image.stage_select(&encoder).unwrap()
            } else {
                frame
            };
            let nonce = owned.next_nonce().unwrap();
            let (ticket, request) = operation.into_request();
            let request = request.with_barrier(&encoder, nonce, png).unwrap();
            owned.image = Some(image);
            assert!(owned.start(&mut writer, step, request, Some(ticket), nonce));
            let output::Outcome::Sent(sent) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
            else {
                panic!("incomplete write")
            };
            owned.written(sent);
            if let Some(reason) = change {
                owned.revoke(&mut writer, reason);
            } else {
                owned.committed(b"\x1b[3;5H");
            }
            owned.began -= REPLY_TIME;
            owned.tick(&mut writer, &view, true);
            assert_eq!(owned.active.as_ref().unwrap().step, Step::Remove);
            let output::Outcome::Sent(cleanup) =
                writer.graphics.write_once(|b| Ok(b.len()), |_| {})
            else {
                panic!("incomplete cleanup")
            };
            owned.written(cleanup);
            let mut expected = String::new();
            if step == Step::Frame {
                expected.push_str("\x1b_Gi=17,r=2;OK\x1b\\");
            }
            expected.push_str(&format!("\x1b_Gi={};OK\x1b\\", nonce.get()));
            let input = format!("{expected}\x1b_Gi={};OK\x1b\\", owned.nonce);
            let mut queue = super::super::VecDeque::new();
            owned.route_input(input.as_bytes(), &mut queue, &writer, owned.began.elapsed());
            assert_eq!(queue.make_contiguous(), expected.as_bytes(), "{step:?}");
            assert!(owned.active.as_ref().unwrap().completion.is_some());
        }
    }
}

#[test]
fn quiet_delete_only_drains_the_previous_frame_pair_until_handoff() {
    use crate::graphics::reply::Expected;

    let mut view = TerminalObservation::new(24, 80);
    view.advance_unlimited(b"\x1b[?2026l");
    for case in ["queued", "sent", "expired", "app", "resume", "paste", "gap"] {
        let mut owned = idle_owner();
        let mut writer = TerminalWriter::default();
        let mut queue = super::super::VecDeque::new();
        let id = ImageId::new(17).unwrap();
        owned.image = Some(Image::from_uploaded(
            id,
            PlacementId::new(1).unwrap(),
            PixelSize::new(16, 16).unwrap(),
            ImageKind::Animated,
        ));
        owned.disabled = true;
        let tag = owned.next_nonce().unwrap();
        let pair = format!("\x1b_Gi=17,r=2;OK\x1b\\\x1b_Gi={};OK\x1b\\", tag.get());
        owned.input.drain_frame(
            Expected::Image {
                image: id,
                frame: NonZeroU32::new(2),
                placement: None,
            },
            tag,
        );
        owned.tick(&mut writer, &view, true);
        owned.began -= REPLY_TIME;
        if case == "gap" {
            // Input that bypassed inspection before the unsent delete expired.
            owned.route_input(b"x", &mut queue, &writer, owned.began.elapsed());
            assert_eq!(queue.pop_front(), Some(b'x'));
        }
        owned.tick(&mut writer, &view, true);
        assert!(!owned.hold_application());
        assert!(owned.deadline().is_none());
        if case != "queued" {
            let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
            else {
                panic!()
            };
            owned.written(op);
        }
        match case {
            "expired" => owned.began -= REPLY_TIME,
            "app" => owned.committed(b"app"),
            "resume" => owned.revoke(&mut writer, RevokeReason::Resume),
            _ => {}
        }
        let now = owned.began.elapsed();
        let data = if case == "paste" {
            format!("\x1b[200~{pair}\x1b[201~")
        } else {
            format!("key{pair}{pair}")
        };
        owned.route_input(data.as_bytes(), &mut queue, &writer, now);
        let expected = if matches!(case, "queued" | "sent") {
            format!("key{pair}")
        } else {
            data
        };
        assert_eq!(queue.make_contiguous(), expected.as_bytes(), "{case}");
        assert!(owned.deadline().is_none());
        assert_eq!(owned.summary.frame_uploads_acknowledged, 0);
    }
}

#[test]
fn unsent_delete_releases_application_and_never_retries_after_handoff() {
    use super::super::TerminalAttempt;

    let mut view = TerminalObservation::new(24, 80);
    view.advance_unlimited(b"\x1b[?2026l");
    let image = |id| {
        Image::from_uploaded(
            ImageId::new(id).unwrap(),
            PlacementId::new(1).unwrap(),
            PixelSize::new(16, 16).unwrap(),
            ImageKind::Static,
        )
    };
    for (overlays, resume, partial) in [
        (true, false, false),
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let mut owned = idle_owner();
        owned.disabled = true;
        owned.image = Some(image(17));
        if overlays {
            owned.overlays = test_overlays();
            for (i, overlay) in owned.overlays.iter_mut().flatten().enumerate() {
                overlay.image = Some(image(18 + i as u32));
            }
        }
        let mut writer = TerminalWriter::default();
        owned.tick(&mut writer, &view, true);
        assert!(owned.hold_application());
        assert!(matches!(
            writer
                .graphics
                .write_once(|_| Err(std::io::ErrorKind::WouldBlock.into()), |_| {}),
            output::Outcome::Pending
        ));
        owned.began -= REPLY_TIME;
        owned.tick(&mut writer, &view, true);
        assert!(!owned.hold_application());
        assert!(!owned.has_cleanup());
        assert!(owned.deadline().is_none());
        assert!(
            owned
                .diagnostics
                .contains(&SessionDiagnostic::GraphicsCleanupUncertain)
        );
        assert!(!owned.summary.removal_barrier_observed);
        let mut wire = Vec::new();
        if partial {
            assert!(matches!(
                writer
                    .graphics
                    .write_once(|_| Ok(1), |b| wire.extend_from_slice(b)),
                output::Outcome::Pending
            ));
            assert!(writer.graphics.is_started());
        }
        if resume {
            owned.revoke(&mut writer, RevokeReason::Resume);
        }
        let app = b"\x1b_Ga=d,d=I,i=17,q=0\x1b\\APP";
        let mut bytes = super::super::VecDeque::from(app.to_vec());
        owned.app_bytes(app, &view, &mut writer);
        for _ in 0..5 {
            let admission = owned.admission(&view);
            if !writer.needs_write(&bytes, admission) {
                break;
            }
            match writer.write_once(
                &mut bytes,
                admission,
                |b| {
                    wire.extend_from_slice(b);
                    Ok(b.len())
                },
                |_| {},
            ) {
                TerminalAttempt::Graphics(output::Outcome::Sent(op)) => owned.written(op),
                TerminalAttempt::Application(Ok(())) => (),
                _ => panic!("unexpected write result"),
            }
        }
        let mut expected = Vec::new();
        if !resume {
            if overlays {
                expected
                    .extend_from_slice(b"\x1b_Ga=d,d=I,i=18,q=2\x1b\\\x1b_Ga=d,d=I,i=19,q=2\x1b\\");
            }
            expected.extend_from_slice(b"\x1b_Ga=d,d=I,i=17,q=2\x1b\\");
        }
        expected.extend_from_slice(app);
        assert_eq!(wire, expected);
        assert!(!owned.summary.removal_acknowledged);
        assert!(!owned.summary.removal_barrier_observed);
        assert!(!owned.has_cleanup());
        assert!(!writer.graphics.has_pending());
    }
}

#[test]
fn direct_nonces_skip_every_subset_of_child_queries_without_wrapping() {
    for base in [16, u32::MAX - 4] {
        for mask in 0..16 {
            let mut owned = idle_owner();
            owned.nonce = base;
            let mut free = Vec::new();
            for offset in 0..4 {
                let id = base + offset + 1;
                if mask & (1 << offset) == 0 {
                    free.push(id);
                } else {
                    let query = format!("\x1b_Gi={id},s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
                    for byte in query.as_bytes().chunks(1) {
                        owned.committed(byte);
                    }
                }
            }
            for expected in free.into_iter().map(Some).chain([base.checked_add(5)]) {
                assert_eq!(
                    owned.next_nonce().map(ImageId::get),
                    expected,
                    "base={base}, mask={mask:04b}"
                );
            }
        }
    }
}

#[test]
fn losing_output_proof_releases_only_unfinished_replies_at_every_cut() {
    let encoder = Encoder::new(Transport::Direct, CAPACITY).unwrap();
    let png = HeaderCheckedPng::new(PROBE_PNG).unwrap();
    let action = b"\x1b_Gi=17,I=42;OK\x1b\\";
    let nonce = idle_owner().next_nonce().unwrap();
    let barrier = format!("\x1b_Gi={};OK\x1b\\", nonce.get());
    let pair = [action.as_slice(), barrier.as_bytes()].concat();
    for cut in 0..=pair.len() {
        for (output, lost) in [(b"\x1b[0m".as_slice(), false), (b"\x1b[99999m", true)] {
            let mut owned = idle_owner();
            let mut writer = TerminalWriter::default();
            assert_eq!(owned.next_nonce(), Some(nonce));
            let request = encoder
                .allocate(NonZeroU32::new(42).unwrap(), png)
                .unwrap()
                .with_barrier(&encoder, nonce, png)
                .unwrap();
            assert!(owned.start(&mut writer, Step::Allocate, request, None, nonce));
            let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
            else {
                panic!("incomplete allocation")
            };
            owned.written(op);
            let now = owned.ledger.deadline().unwrap() - REPLY_TIME;
            let mut queue = super::super::VecDeque::new();
            owned.route_input(&pair[..cut], &mut queue, &writer, now);
            owned.committed(output);
            owned.route_input(&pair[cut..], &mut queue, &writer, now);
            owned.route_input(b"key", &mut queue, &writer, now);

            // A complete ACK is already consumed. A partial one still belongs
            // to the child if the next write made correlation impossible.
            let cancelled = lost && cut < pair.len();
            let keep_from = if !cancelled {
                pair.len()
            } else if cut < action.len() {
                0
            } else {
                action.len()
            };
            let expected = [&pair[keep_from..], b"key"].concat();
            assert_eq!(queue.make_contiguous(), expected, "lost={lost} cut={cut}");
            let completion = owned.active.as_ref().unwrap().completion.unwrap();
            assert_eq!(
                completion.outcome,
                if cancelled {
                    Outcome::Cancelled
                } else {
                    Outcome::PositiveAction
                }
            );
        }
    }
}

#[test]
fn artwork_needs_the_original_target_and_all_copy_cells() {
    use crate::session::{OwnedCopyFrame, OwnedCopyLine, OwnedCopySpan};

    let mut owned = idle_owner();
    owned.committed(b"\x1b[?1049h\x1b[0m\x1b[2Jx\x1b[3;3H\x1b[?2026l");
    let hero = CellRegion {
        row: 4,
        column: 10,
        width: 4,
        height: 1,
    };
    let draw = |row| {
        Draw::sample(
            OwnedCopyFrame {
                lines: vec![OwnedCopyLine {
                    row,
                    column: hero.column,
                    spans: vec![OwnedCopySpan {
                        text: "OK".into(),
                        foreground: [255; 3],
                        bold: false,
                    }],
                }],
                next_change_us: None,
            },
            CellRegion { row, ..hero },
            80,
        )
        .unwrap()
    };
    owned.copy_drawn = Some(draw(6));
    owned.copy_staged = Some(draw(8));
    let targets = |height| {
        Some(OwnedTargets {
            decoration: Some(CellRegion { height, ..hero }),
            title: None,
            badge: None,
        })
    };
    let gap = b"\x1b[6;11Hgap\x1b[3;3H";
    assert!(!owned.preserves_artwork(None, hero, None, gap));
    assert!(!owned.preserves_artwork(targets(4), hero, None, gap));
    assert!(owned.preserves_artwork(targets(5), hero, None, gap));
    for row in [5, 7, 9] {
        // Column 14 is a scratch cell for restoring the REP source on copy rows.
        let update = format!("\x1b[{row};14H\x1b[3;3H");
        assert!(!owned.preserves_artwork(targets(5), hero, None, update.as_bytes()));
    }
}
