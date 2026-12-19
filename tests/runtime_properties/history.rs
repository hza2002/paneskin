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

fn idle_owner() -> Owned {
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

#[test]
fn failed_child_without_candidate_never_blames_graphics() {
    for loaded in [false, true] {
        for attempts in 0..4 {
            let mut owned = idle_owner();
            owned.summary.metadata_loaded = loaded;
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

#[test]
fn rejecting_an_overlay_cannot_disable_other_layers() {
    for id in OverlayId::ALL {
        for (source, length) in [(1, 64), (255, 64), (0, 0), (0, u64::MAX)] {
            let (_fixture, worker, hero) = super::super::graphics_allocation::cached_frame();
            let mut owned = idle_owner();
            owned.worker = Some(worker);
            owned.disabled = false;
            owned.frame = Some(hero);
            owned.overlays = ["badge", "title"].map(|clip| {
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
            });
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
