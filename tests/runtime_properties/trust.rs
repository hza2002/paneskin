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
