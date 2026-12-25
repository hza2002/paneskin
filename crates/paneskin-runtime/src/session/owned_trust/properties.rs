use super::*;

fn area() -> CellRegion {
    CellRegion {
        row: 1,
        column: 1,
        width: 8,
        height: 3,
    }
}

#[test]
fn braille_spinners_only_invalidate_intersecting_cells() {
    let mut trust = OwnedTrust::new(8, 12);
    trust.advance(b"\x1b[?1049h\x1b[2J\x1b[6;3H\x1b[?2026l");
    for value in 0x2800..=0x28ff {
        let glyph = char::from_u32(value).unwrap();
        for row in [2, 3, 6, 7] {
            let update = format!("\x1b[{row};3H{glyph}\x1b[6;3H");
            assert_eq!(
                trust.preserves(area(), update.as_bytes()),
                row >= 6,
                "{update:?}"
            );
        }
    }
}

#[test]
fn program_status_changes_no_cells_only_for_bounded_names() {
    let mut trust = OwnedTrust::new(8, 12);
    trust.advance(b"\x1b[?1049h\x1b[2J\x1b[6;3H\x1b[?2026l");
    for state in ["idle", "working"] {
        for length in [0, 1, 2, 8, 32, 63, 64, 65] {
            let report = format!("\x1b]7501;state={state}:app={}\x1b\\", "x".repeat(length));
            assert_eq!(
                trust.preserves(area(), report.as_bytes()),
                (1..=64).contains(&length),
                "{report:?}"
            );
        }
    }
}

#[test]
fn direction_arrows_have_local_damage_across_utf8_splits() {
    for arrow in ['←', '↑', '→', '↓'] {
        for row in [2, 3, 4, 6, 7] {
            let mut trust = OwnedTrust::new_tmux(8, 12);
            trust.advance(b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[6;3H");
            let update = format!("\x1b[{row};3H{arrow}\x1b[6;3H");
            assert_eq!(
                trust.preserves_tmux(area(), update.as_bytes()),
                row > 4,
                "{update:?}"
            );
            for byte in update.as_bytes().chunks(1) {
                trust.advance(byte);
            }
            assert!(trust.tmux_cursor().is_some(), "{update:?}");
        }
    }
}

#[test]
fn truncated_headers_recover_after_expand() {
    use crate::observation::TerminalObservation;
    use std::time::Duration;
    for width in 8..=16 {
        let mut trust = OwnedTrust::new_tmux(10, 24);
        let mut grid = TerminalObservation::new_tmux(10, 24);
        for (columns, frame) in [
            (24, "\x1b[?1049h\x1b[0m\x1b[2J\x1b[9;2H"),
            (width, "\x1b[H\x1b[2JClaude…\x1b[9;2H"),
            (24, "\x1b[H\x1b[2JClaude Code\x1b[9;2H"),
        ] {
            if columns != grid.view().unwrap().columns() {
                trust.resize_tmux(10, columns);
                grid.resize(10, columns);
            }
            trust.advance(frame.as_bytes());
            grid.advance_with_clock(frame.as_bytes(), || Duration::ZERO);
        }
        assert!(
            trust.authorize(&grid.view().unwrap(), area()).is_some(),
            "width={width}"
        );
    }
}

#[test]
fn coalesced_resize_requires_fresh_cells_without_abandoning_image_ids() {
    use crate::observation::TerminalObservation;

    let repaint = b"\x1b[0m\x1b[2J\x1b[1;3Hx\x1b[9;2H";
    for split in 0..=repaint.len() {
        let mut trust = OwnedTrust::new_tmux(10, 24);
        let mut model = TerminalObservation::new_tmux(10, 24);
        let start = b"\x1b[?1049h\x1b[1;3HOLD\x1b[9;2H";
        trust.advance(start);
        model.advance_unlimited(start);
        trust.resize_tmux(12, 24);
        model.resize(12, 24);
        for bytes in [&repaint[..split], &repaint[split..]] {
            trust.advance(bytes);
            model.advance_unlimited(bytes);
        }
        let view = model.view().unwrap();
        trust.recheck_tmux_repaint();
        assert!(trust.is_valid(), "the parser still observed every byte");
        assert!(trust.needs_tmux_recovery());
        assert!(trust.tmux_cursor().is_none());
        assert!(trust.authorize(&view, area()).is_none());
        let witness = (0, 2, 'x');
        assert_eq!(trust.recovery_witness(), Some(witness));
        assert!(!trust.recover_tmux_region(&view, Some(area()), (0, 2, 'O')));
        assert!(!trust.recover_tmux_region(&view, Some(CellRegion { row: 0, ..area() }), witness));
        assert!(trust.recover_tmux_region(&view, Some(area()), witness));
        assert!(!trust.needs_tmux_recovery());
        assert!(trust.authorize(&view, area()).is_some());
        assert!(
            trust
                .authorize(&view, CellRegion { row: 5, ..area() })
                .is_none()
        );
    }
}

#[test]
fn resize_evidence_cannot_outlive_application_output_or_another_resize() {
    for update in [b"ordinary".as_slice(), b"\x1b_Ga=d,d=I,i=1\x1b\\", b""] {
        let mut trust = OwnedTrust::new_tmux(10, 24);
        trust.advance(b"\x1b[?1049h\x1b[0m\x1b[1;3HOLD\x1b[9;2H");
        trust.resize_tmux(12, 24);
        trust.advance(b"\x1b[9;2H");
        trust.recheck_tmux_repaint();
        assert!(trust.recovery_witness().is_none());
        trust.advance(b"\x1b[2J\x1b[1;3Hx\x1b[9;2H");
        trust.recheck_tmux_repaint();
        assert_eq!(trust.recovery_witness(), Some((0, 2, 'x')));
        if update.is_empty() {
            trust.resize_tmux(10, 24);
        } else {
            trust.advance(update);
        }
        assert!(trust.recovery_witness().is_none());
        assert_eq!(trust.is_valid(), !update.starts_with(b"\x1b_G"));
    }
}

#[test]
fn artwork_checks_each_occupied_rectangle_and_the_route_cursor() {
    let rect = |row| CellRegion {
        row,
        column: 3,
        width: 4,
        height: 1,
    };
    for tmux in [false, true] {
        let mut trust = if tmux {
            OwnedTrust::new_tmux(12, 24)
        } else {
            OwnedTrust::new(12, 24)
        };
        trust.advance(b"\x1b[?1049h\x1b[0m\x1b[2J\x1b[11;2H\x1b[?2026l");
        let mut artwork = ArtworkRegions {
            hero: rect(1),
            staged_hero: tmux.then(|| rect(3)),
            copy: [Some(rect(5)), Some(rect(7))],
        };
        // Direct copy must restore REP. A tmux placement needs an exact anchor.
        assert_eq!(trust.preserves_artwork(artwork, b""), tmux);
        assert_eq!(trust.preserves_artwork(artwork, b"x"), !tmux);
        trust.advance(b"x\x1b[11;2H");
        for row in 1..=10 {
            let update = format!("\x1b[{row};4H\x1b[11;2H");
            let hit = matches!(row, 2 | 6 | 8) || tmux && row == 4;
            assert_eq!(trust.preserves_artwork(artwork, update.as_bytes()), !hit);
        }
        for bad in [
            CellRegion {
                height: 0,
                ..rect(7)
            },
            rect(12),
            rect(u16::MAX),
            CellRegion {
                column: 1,
                ..rect(10)
            },
        ] {
            artwork.copy[1] = Some(bad);
            assert!(!trust.preserves_artwork(artwork, b"x\x1b[11;2H"));
        }
    }
}

#[test]
fn artwork_requires_pen_evidence_in_tmux_and_rep_only_for_direct_copy() {
    let hero = ArtworkRegions {
        hero: area(),
        staged_hero: None,
        copy: [None; 2],
    };
    let with_copy = ArtworkRegions {
        copy: [
            Some(CellRegion {
                row: 5,
                height: 1,
                ..area()
            }),
            None,
        ],
        ..hero
    };
    let start = b"\x1b[?1049h\x1b[8;2H\x1b[?2026l";
    let mut direct = OwnedTrust::new(10, 24);
    direct.advance(start);
    assert!(direct.preserves_artwork(hero, b""));
    assert!(!direct.preserves_artwork(with_copy, b""));
    assert!(direct.preserves_artwork(with_copy, b"X\x1b[8;2H"));
    assert!(!direct.preserves_artwork(
        ArtworkRegions {
            staged_hero: Some(area()),
            ..hero
        },
        b""
    ));
    let mut pane = OwnedTrust::new_tmux(10, 24);
    pane.advance(start);
    for artwork in [hero, with_copy] {
        // Known colors cannot substitute for an interior cursor anchor.
        assert!(!pane.preserves_artwork(artwork, b"\x1b[0m\x1b[8;1H"));
        for style in ["", "31", "44", "31;44", "0", "38;2;2;3;4;49", "9999;0"] {
            let batch = if style.is_empty() {
                String::new()
            } else {
                format!("\x1b[{style}m\x1b[8;2H")
            };
            assert_eq!(
                pane.preserves_artwork(artwork, batch.as_bytes()),
                matches!(style, "31;44" | "0" | "38;2;2;3;4;49"),
                "style={style}"
            );
        }
    }
}
