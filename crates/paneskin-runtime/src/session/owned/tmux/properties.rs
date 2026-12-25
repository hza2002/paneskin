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

fn queued_retry(view: &TerminalObservation) -> (Owned, TerminalWriter, Arc<AtomicU64>) {
    let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
    let coverage = probe.track_cleanup_route();
    let mut owned = tests::test_pane_with_clients(Some(probe), test_clients(10, 20));
    owned.disabled = false;
    let surface = owned.tmux.as_mut().unwrap();
    surface.deferred.hero = true;
    coverage.store(surface.snapshot, Ordering::Release);
    let mut writer = TerminalWriter::default();
    owned.tmux_tick(&mut writer, view, false);
    assert!(writer.graphics.is_removal());
    (owned, writer, coverage)
}

#[test]
fn coverage_loss_cancels_only_unstarted_deletes_at_every_byte() {
    let view = TerminalObservation::new_tmux(24, 80);
    let (mut owned, mut writer, coverage) = queued_retry(&view);
    let surface = owned.tmux.as_ref().unwrap();
    let snapshot = surface.snapshot;
    let delete = surface.encoder.delete().unwrap();
    for cut in 0..delete.len() {
        let mut wire = Vec::new();
        if cut > 0 {
            let prefix = writer
                .graphics
                .write_once(|_| Ok(cut), |b| wire.extend_from_slice(b));
            assert!(matches!(prefix, output::Outcome::Pending));
        }
        coverage.store(0, Ordering::Release);
        owned.tmux_tick(&mut writer, &view, false);
        assert_eq!(writer.graphics.has_pending(), cut > 0, "cut={cut}");
        if cut > 0 {
            let tail = writer
                .graphics
                .write_once(|b| Ok(b.len()), |b| wire.extend_from_slice(b));
            let output::Outcome::Sent(sent) = tail else {
                panic!("truncated delete at {cut}")
            };
            owned.tmux_written(sent);
            assert_eq!(wire, delete, "cut={cut}");
        }
        // Finishing an open envelope for a subset cannot retire the ID.
        assert!(!owned.hold_application());
        assert!(owned.tmux.as_ref().unwrap().cleanup_unproven());
        coverage.store(snapshot, Ordering::Release);
        owned.tmux_tick(&mut writer, &view, false);
        assert!(writer.graphics.is_removal(), "cut={cut}");
    }
    let output::Outcome::Sent(sent) = writer.graphics.write_once(|b| Ok(b.len()), |_| {}) else {
        panic!("missing final retry")
    };
    owned.tmux_written(sent);
    assert!(!owned.tmux.as_ref().unwrap().cleanup_unproven());
}

#[test]
fn delete_admission_rechecks_both_client_and_coverage_snapshots() {
    let view = TerminalObservation::new_tmux(24, 80);
    let (owned, writer, coverage) = queued_retry(&view);
    let surface = owned.tmux.as_ref().unwrap();
    let snapshot = surface.snapshot;
    // A different generation can have identical cell dimensions. Either
    // publication can race the writable event after the last session tick.
    let routes = [snapshot, 0, TMUX_HIDDEN_SNAPSHOT, snapshot + (1 << 32)];
    for client in routes {
        surface.clients.store(client, Ordering::Release);
        for covered in routes {
            coverage.store(covered, Ordering::Release);
            for empty in [false, true] {
                assert_eq!(
                    writer.graphics_next(empty, owned.admission(&view)),
                    client == snapshot && covered == snapshot,
                    "client={client}, coverage={covered}, empty={empty}"
                );
            }
        }
    }
}

#[test]
fn restored_coverage_cannot_revive_a_delete_after_child_takeover() {
    for (output, takeover) in [
        (b"\x1b[2;2H".as_slice(), false),
        // End synchronized output explicitly so framing alone cannot block
        // the retry after passthrough made ownership uncertain.
        (b"\x1bPtmux;child\x1b\\\x1b[?2026l", true),
    ] {
        for cut in 0..=output.len() {
            let mut view = TerminalObservation::new_tmux(24, 80);
            let (mut owned, mut writer, coverage) = queued_retry(&view);
            let snapshot = owned.tmux.as_ref().unwrap().snapshot;
            coverage.store(0, Ordering::Release);
            for part in [&output[..cut], &output[cut..]] {
                view.advance_unlimited(part);
                owned.committed(part);
            }
            assert!(view.is_ground());
            assert_eq!(view.synchronized_update(), SynchronizedUpdate::Disabled);
            coverage.store(snapshot, Ordering::Release);
            assert_eq!(
                writer.graphics_next(false, owned.admission(&view)),
                !takeover,
                "takeover={takeover}, cut={cut}"
            );
            owned.tmux_tick(&mut writer, &view, false);
            assert_eq!(
                writer.graphics.is_removal(),
                !takeover,
                "takeover={takeover}, cut={cut}"
            );
            assert_eq!(
                owned
                    .diagnostics
                    .contains(&SessionDiagnostic::GraphicsCleanupUncertain),
                takeover
            );
            assert!(!owned.hold_application());
        }
    }
}

#[test]
fn startup_audit_outcome_applies_only_to_the_first_grid_change() {
    for failed in [false, true] {
        for pending in [false, true] {
            for resizes in 0..=2 {
                let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
                let layout = probe.track_layout();
                assert!(layout.publish_grid(0, NonZeroU32::new(1), true));
                let clients = test_clients(10, 20);
                if failed {
                    probe.hint_resize();
                    let audit = layout.begin_audit();
                    clients.current.store(0, Ordering::Release);
                    assert!(layout.finish_audit(audit));
                }
                if pending {
                    probe.hint_resize();
                }
                let mut owned = tests::test_pane_with_clients(Some(probe), clients);
                let surface = owned.tmux.as_mut().unwrap();
                for _ in 0..resizes {
                    surface.note_resize();
                }
                let audit = layout.begin_audit();
                let epoch = 1 + resizes.max(1);
                assert!(layout.publish_grid(0, NonZeroU32::new(epoch), false));
                surface.clients.store(surface.snapshot, Ordering::Release);
                if pending {
                    assert_eq!(surface.reconcile_grid(), None);
                    assert!(layout.finish_audit(audit));
                }
                // Later signals cannot account for a gap before construction.
                let first = if failed || pending {
                    Some(GridChange::RecheckRepaint)
                } else if resizes == 0 {
                    Some(GridChange::Unobserved)
                } else {
                    None
                };
                assert_eq!(
                    surface.reconcile_grid(),
                    first,
                    "failed={failed}, pending={pending}, resizes={resizes}"
                );
                assert_eq!(surface.reconcile_grid(), None);
                assert!(layout.publish_grid(0, NonZeroU32::new(epoch + 1), false));
                assert_eq!(surface.reconcile_grid(), Some(GridChange::Unobserved));
            }
        }
    }
}
