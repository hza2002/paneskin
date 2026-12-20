use super::*;

#[test]
fn rejected_recovery_never_shortens_a_longer_retry() {
    for delay in [1, 2, 5, 10] {
        let (probe, _requests, results) = TmuxBlankProbe::pair();
        let mut owned = Owned::new_tmux(
            OwnedThemeChoice::Random(Vec::new()),
            Winsize {
                ws_row: 24,
                ws_col: 80,
                ws_xpixel: 800,
                ws_ypixel: 480,
            },
            test_clients(10, 20),
            ImageIdLease::reserve().unwrap(),
            None,
            Some(probe),
            Arc::new(polling::Poller::new().unwrap()),
        );
        let committed = TerminalObservation::new_tmux(24, 80);
        let status = committed.view().unwrap().status();
        let request = TmuxBlankRequest {
            version: status.observed_bytes,
            rows: 24,
            columns: 80,
            cursor_row: 0,
            cursor_column: 0,
            region: Some(CellRegion {
                row: 8,
                column: 10,
                width: 2,
                height: 2,
            }),
            witness_row: 1,
            witness_column: 0,
            witness: 'X',
            overlay: None,
        };
        owned.locate = Box::new(move |_| {
            Ok(OwnedTargets {
                decoration: request.region,
                badge: None,
                title: None,
            })
        });
        owned.trust.invalidate();
        let earliest = Instant::now() + Duration::from_secs(delay);
        let surface = owned.tmux.as_mut().unwrap();
        surface.expect_capture(request, status.epoch);
        surface.blank_retry_after = Some(earliest);
        results
            .send(TmuxBlankResult {
                request,
                default_blank: false,
                overlay: None,
            })
            .unwrap();
        owned.tmux_probe_pane(&committed);
        let surface = owned.tmux.as_ref().unwrap();
        assert_eq!(surface.blank_retry_version, Some(request.version));
        assert!(surface.blank_retry_after >= Some(earliest), "delay={delay}");
    }
}

#[test]
fn style_capture_requires_both_a_fresh_version_and_a_matching_target() {
    let header = CellRegion {
        row: 1,
        column: 1,
        width: 2,
        height: 1,
    };
    let band = CellRegion {
        row: 4,
        column: 1,
        width: 8,
        height: 2,
    };
    for extra in 0..=3 {
        for (moved, resized) in [(false, false), (true, false), (false, true)] {
            let (mut probe, _requests, results) = TmuxBlankProbe::pair();
            let layout = probe.track_layout();
            if resized {
                assert!(layout.publish_grid(0, NonZeroU32::new(1), true));
            }
            let mut owned = Owned::new_tmux(
                OwnedThemeChoice::Random(Vec::new()),
                Winsize {
                    ws_row: 10,
                    ws_col: 20,
                    ws_xpixel: 200,
                    ws_ypixel: 200,
                },
                test_clients(10, 20),
                ImageIdLease::reserve().unwrap(),
                None,
                Some(probe),
                Arc::new(polling::Poller::new().unwrap()),
            );
            owned.trust.enable_tmux_badge_backup();
            owned.tmux.as_mut().unwrap().overlays[OverlayId::Title.index()] =
                Some(PaneOverlay::default());
            let mut model = TerminalObservation::new_tmux(10, 20);
            let welcome = b"\x1b[?1049h\x1b[2J\x1b[2;2H\x1b[91;40m>\x1b[39;49;22;27m\x1b[9;2H";
            owned.trust.advance(welcome);
            model.advance_with_clock(welcome, || Duration::ZERO);
            let status = model.view().unwrap().status();
            let request = TmuxBlankRequest {
                version: status.observed_bytes,
                rows: 10,
                columns: 20,
                cursor_row: 8,
                cursor_column: 1,
                region: Some(band),
                witness_row: 1,
                witness_column: 1,
                witness: '>',
                overlay: Some(header),
            };
            let surface = owned.tmux.as_mut().unwrap();
            surface.expect_capture(request, status.epoch);
            if resized {
                // A round trip can leave every other request field unchanged.
                assert!(layout.publish_grid(0, NonZeroU32::new(3), false));
                assert_eq!(surface.reconcile_grid(), Some(GridChange::Unobserved));
            }
            for _ in 0..extra {
                let bytes = b"\x1b[9;2H";
                owned.trust.advance(bytes);
                model.advance_with_clock(bytes, || Duration::ZERO);
            }
            owned.locate = Box::new(move |_| {
                Ok(OwnedTargets {
                    decoration: Some(band),
                    badge: None,
                    title: Some(if moved {
                        CellRegion {
                            column: 3,
                            ..header
                        }
                    } else {
                        header
                    }),
                })
            });
            results
                .send(TmuxBlankResult {
                    request,
                    default_blank: true,
                    overlay: Some(vec![
                        TmuxCapturedCell {
                            glyph: '>',
                            sgr: vec![0, 91, 40, 1],
                        },
                        TmuxCapturedCell {
                            glyph: ' ',
                            sgr: vec![0],
                        },
                    ]),
                })
                .unwrap();
            let view = model.view().unwrap();
            assert!(owned.trust.tmux_backup(&view, header).is_none());
            owned.tmux_probe_pane(&model);
            assert_eq!(
                owned.trust.tmux_backup(&view, header).is_some(),
                extra == 0 && !moved && !resized,
                "extra={extra}, moved={moved}, resized={resized}"
            );
        }
    }
}
