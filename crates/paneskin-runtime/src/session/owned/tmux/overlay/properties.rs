use super::*;

fn title_backup() -> Backup {
    let mut trust = OwnedTrust::new_tmux(10, 40);
    trust.enable_tmux_badge_backup();
    let mut model = TerminalObservation::new_tmux(10, 40);
    let startup = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[2;4HTitle\x1b[9;2H";
    trust.advance(startup);
    model.advance_with_clock(startup, || Duration::ZERO);
    let area = CellRegion {
        row: 1,
        column: 3,
        width: 5,
        height: 1,
    };
    trust.tmux_backup(&model.view().unwrap(), area).unwrap()
}

#[test]
fn first_placement_and_one_isolated_repaint_need_no_backoff() {
    for waiting in [1, 2, 16, CAPACITY] {
        let mut pane = PaneOverlay::new(ImageIdLease::reserve().unwrap());
        assert!(pane.retry_after.is_none(), "verified first placement");
        pane.staged = Some(title_backup());
        pane.finish_draw(test_clients(10, 20).baseline);
        pane.waiting_app = waiting;
        assert_eq!(pane.finish_removal(OverlayId::Badge, false), waiting);
        assert!(pane.retry_after.is_none(), "isolated repaint");
    }
}

#[test]
fn geometry_changes_and_native_text_do_not_create_upload_contention() {
    for (id, lost) in [(OverlayId::Title, false), (OverlayId::Badge, true)] {
        let mut pane = PaneOverlay::new(ImageIdLease::reserve().unwrap());
        for waiting in [1, 2, 4, 16, 64] {
            pane.drawn = Some(title_backup());
            pane.waiting_app = waiting;
            assert_eq!(pane.finish_removal(id, lost), waiting);
            assert!(
                pane.retry_after.is_none(),
                "geometry lost={lost}, waiting={waiting}"
            );
        }
    }
}

fn header_only(badge: bool, title: bool) -> Owned {
    let (probe, _requests, _results) = TmuxBlankProbe::pair();
    let mut owned = Owned::new_tmux(
        OwnedThemeChoice::Random(Vec::new()),
        Winsize {
            ws_row: 10,
            ws_col: 40,
            ws_xpixel: 400,
            ws_ypixel: 200,
        },
        test_clients(10, 20),
        ImageIdLease::reserve().unwrap(),
        [badge, title].map(|on| on.then(|| ImageIdLease::reserve().unwrap())),
        Some(probe),
        Arc::new(polling::Poller::new().unwrap()),
    );
    owned.disabled = false;
    let surface = owned.tmux.as_mut().unwrap();
    for layer in surface.overlays.iter_mut().flatten() {
        layer.drawn = Some(title_backup());
    }
    owned
}

#[test]
fn visible_headers_alone_can_join_a_synchronized_redraw() {
    for (badge, title) in [(false, false), (true, false), (false, true)] {
        let mut owned = header_only(badge, title);
        assert_eq!(owned.may_join_application(), badge || title);
        owned.tmux.as_mut().unwrap().withdraw = true;
        assert!(!owned.may_join_application());
    }
}

#[test]
fn proven_headers_need_no_additional_target_lookups() {
    static LOOKUPS: AtomicU64 = AtomicU64::new(0);
    for count in [1, 2, 10, 100] {
        let mut owned = header_only(false, true);
        owned.locate = Box::new(|_| {
            LOOKUPS.fetch_add(1, Ordering::Relaxed);
            Err("unexpected_lookup")
        });
        let mut model = TerminalObservation::new_tmux(10, 40);
        let startup = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[2;4HTitle\x1b[9;2H";
        owned.trust.advance(startup);
        model.advance_with_clock(startup, || Duration::ZERO);
        assert!(!owned.trust.needs_tmux_blank_probe());
        for _ in 0..count {
            owned.tmux_probe_pane(&model);
        }
        assert_eq!(LOOKUPS.load(Ordering::Relaxed), 0);
    }
}
