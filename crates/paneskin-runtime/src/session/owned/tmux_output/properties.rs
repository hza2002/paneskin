use super::*;
use crate::observation::TerminalObservation;
use crate::session::owned_trust::OwnedTrust;
use std::num::NonZeroU16;

fn panel(column: u16) -> CellRegion {
    CellRegion {
        row: 1,
        column,
        width: 2,
        height: 1,
    }
}

fn rendered(bytes: &[u8]) -> (OwnedTrust, TerminalObservation) {
    let mut trust = OwnedTrust::new_tmux(10, 20);
    trust.enable_tmux_badge_backup();
    let mut model = TerminalObservation::new_tmux(10, 20);
    trust.advance(bytes);
    model.advance_with_clock(bytes, || std::time::Duration::ZERO);
    (trust, model)
}

#[test]
fn raster_reserve_covers_old_rows_checkpoints_and_per_cell_copy_styles() {
    use crate::session::owned_copy::{Draw, OwnedCopyFrame, OwnedCopyLine, OwnedCopySpan};
    let png = HeaderCheckedPng::new(super::super::PROBE_PNG).unwrap();
    let id = ImageId::new(u32::MAX).unwrap();
    let anchor = Anchor {
        row: 98,
        column: 123,
    };
    let pen = Rendition::default();
    for (width, height, rows) in [(80, 24, 3), (498, 16, 8), (20, 18, 0)] {
        let old = CellRegion {
            width,
            height: 32,
            ..panel(0)
        };
        let region = CellRegion {
            height: height + rows,
            ..old
        };
        let area = CellRegion { height, ..region };
        let copy = (rows > 0).then(|| {
            let frame = OwnedCopyFrame {
                next_change_us: None,
                lines: (0..rows)
                    .map(|row| OwnedCopyLine {
                        row: area.row + area.height + row,
                        column: 0,
                        spans: (0..usize::from(width).min(OwnedCopyLine::MAX_BYTES))
                            .map(|_| OwnedCopySpan {
                                text: "x".into(),
                                foreground: [255; 3],
                                bold: true,
                            })
                            .collect(),
                    })
                    .collect(),
            };
            let draw = Draw::sample_tmux(frame, region, width + 1).unwrap();
            draw.tmux_bytes(Some(&draw), anchor, pen)
        });
        let previous_copy = (rows > 0).then_some(CellRegion {
            height: rows,
            ..region
        });
        let reserve = relayout_reserve(region, old, rows, previous_copy);
        let output = TmuxOutput::new(id, crate::session::output::MAX_TRANSACTION_BYTES);
        let wire = output
            .relayout(old, area, Some(png), anchor, pen, copy.as_deref())
            .unwrap();
        let body = &wire[output.upload(area, png).unwrap().bytes().len()..];
        let repeated = repeat_fixture(body);
        for bytes in [body, repeated.as_slice()] {
            assert!(
                bytes.len() <= reserve,
                "{width}x{height}, {rows} lines need {}, reserved {reserve}",
                bytes.len()
            );
        }
    }
}

#[test]
fn the_actual_placement_size_determines_admission() {
    let id = ImageId::new(42).unwrap();
    let anchor = Anchor { row: 20, column: 5 };
    for height in [1, 8, 24] {
        let area = CellRegion {
            height,
            width: 8,
            ..panel(1)
        };
        let encode =
            |limit| TmuxOutput::new(id, limit).placement(area, anchor, Rendition::default());
        let wire = encode(65536).unwrap();
        assert_eq!(encode(wire.len()).unwrap(), wire);
        assert!(matches!(
            encode(wire.len() - 1),
            Err(Error::TransactionTooLarge)
        ));
    }
}

#[test]
fn opaque_placements_leave_inherited_styles_alone() {
    let png = HeaderCheckedPng::new(include_bytes!(
        "../../../../../../tests/fixtures/graphics/red.png"
    ))
    .unwrap();
    for id in [0x010203, 0x01010203, 0xfe010203] {
        let output = TmuxOutput::new(ImageId::new(id).unwrap(), 65536);
        for column in [1, 3, 11] {
            let area = panel(column);
            let anchor = Anchor { row: 8, column: 1 };
            let pen = Rendition::default();
            let wire = output
                .overlay_initial(area, png, anchor, pen, None)
                .unwrap();
            let expected = output.placement(area, anchor, pen).unwrap();
            assert!(wire.ends_with(&expected));
            assert!(!wire.windows(4).any(|w| w == b"\x1b[0m"));
        }
    }
}

#[test]
fn known_components_suffice_to_restore_matching_header_styles() {
    for color in [31, 35, 92] {
        for weight in [1, 2, 22] {
            let bytes = format!(
                "\x1b[?1049h\x1b[2J\x1b[2;3H\x1b[{color};40;22;{weight};27mAB\x1b[39;49;22;27m\x1b[9;2H"
            );
            let (trust, model) = rendered(bytes.as_bytes());
            let (anchor, pen) = trust.tmux_cursor().unwrap();
            let backup = trust
                .tmux_backup(&model.view().unwrap(), panel(2))
                .expect("matching components");
            let restored = String::from_utf8(backup.restore(anchor, pen)).unwrap();
            assert!(restored.contains('A') && restored.contains('B'));
            assert!(!restored.contains("\x1b[0m"));
        }
    }
}

#[test]
fn transparent_placements_preserve_each_background_in_order() {
    for (left, right) in [(40, 47), (46, 45), (101, 102), (107, 40)] {
        let bytes = format!(
            "\x1b[?1049h\x1b[0m\x1b[2J\x1b[2;3H\x1b[{left}mA\x1b[{right}mB\x1b[0m\x1b[9;2H"
        );
        let (trust, model) = rendered(bytes.as_bytes());
        let area = panel(2);
        let backup = trust.tmux_backup(&model.view().unwrap(), area).unwrap();
        let (anchor, pen) = trust.tmux_cursor().unwrap();
        let output = TmuxOutput::new(ImageId::new(0x010203).unwrap(), 65536);
        let wire = String::from_utf8(
            output
                .placement_bytes(area, anchor, pen, Some(&backup))
                .unwrap(),
        )
        .unwrap();
        let cells: Vec<_> = wire.split('\u{10eeee}').collect();
        assert_eq!(cells.len(), 3);
        assert!(cells[0].ends_with(&format!("\x1b[{left}m")), "{wire:?}");
        assert!(cells[1].ends_with(&format!("\x1b[{right}m")), "{wire:?}");
    }
}

#[test]
fn only_agreeing_panel_edges_override_badge_colors() {
    for left in [40, 41, 45] {
        for right in [40, 41, 45] {
            let bytes = format!(
                "\x1b[?1049h\x1b[0m\x1b[2J\x1b[2;2H\x1b[{left}m \x1b[43mA\x1b[44mB\x1b[{right}m \x1b[0m\x1b[9;2H"
            );
            let (trust, model) = rendered(bytes.as_bytes());
            let backup = trust
                .tmux_badge_backup(&model.view().unwrap(), panel(2))
                .unwrap();
            let mut colors = String::new();
            for column in 0..2 {
                backup.append_background(&mut colors, 0, column).unwrap();
            }
            if left == right {
                assert_eq!(colors, format!("\x1b[{left}m"));
            } else {
                assert_eq!(colors, "\x1b[43m\x1b[44m");
            }
        }
    }
}

#[test]
fn placing_and_erasing_art_never_reset_unrelated_attributes() {
    let anchor = Anchor { row: 8, column: 1 };
    let pen = Rendition::default();
    for id in [0x010203, 0x7f010203, 0xfe010203] {
        let output = TmuxOutput::new(ImageId::new(id).unwrap(), 65536);
        for column in [0, 3, 12] {
            let area = panel(column);
            let placement = output.placement(area, anchor, pen).unwrap();
            let erase = output.erase(area, anchor, pen).unwrap();
            for (bytes, allowed) in [(placement, ["38;2;1;2;3", "39"]), (erase, ["49", "49"])] {
                let wire = String::from_utf8(bytes).unwrap();
                let mut styles = Vec::new();
                for part in wire.split("\x1b[").skip(1) {
                    if let Some(end) = part.find(|c: char| c.is_ascii_alphabetic())
                        && part.as_bytes()[end] == b'm'
                    {
                        styles.push(&part[..end]);
                    }
                }
                assert_eq!(styles, allowed, "{wire:?}");
            }
        }
    }
}

#[test]
fn large_placement_can_revoke_each_row_group_without_repeating_the_anchor() {
    use crate::session::output::{UPDATE_END, UPDATE_START, discard_grid};
    let encoder = TmuxOutput::new(ImageId::new(42).unwrap(), 65536);
    let anchor = Anchor {
        row: 54,
        column: 130,
    };
    let area = CellRegion {
        row: 0,
        column: 10,
        width: 102,
        height: 42,
    };
    let old = CellRegion {
        row: 45,
        column: 2,
        width: 90,
        height: 4,
    };
    let copy = encoder
        .erase(panel(3), anchor, Rendition::default())
        .unwrap();
    for bytes in [
        encoder
            .placement(area, anchor, Rendition::default())
            .unwrap(),
        encoder
            .relayout(old, area, None, anchor, Rendition::default(), Some(&copy))
            .unwrap(),
    ] {
        let start = bytes
            .windows(UPDATE_START.len())
            .position(|w| w == UPDATE_START)
            .unwrap();
        let mut groups = 0;
        for (index, &b) in bytes.iter().enumerate().skip(start) {
            if b != b'f' {
                continue;
            }
            let sent = index + 1;
            assert!(bytes[..sent].ends_with(b"\x1b[55;131f"));
            let mut revoked = bytes.clone();
            let end = discard_grid(&mut revoked, sent);
            assert!(revoked[..end].ends_with(UPDATE_END));
            assert!(
                !revoked[sent..end]
                    .iter()
                    .any(|b| matches!(b, b'H' | b'f' | b'X' | 0xc0..=0xff))
            );
            assert_eq!(discard_grid(&mut revoked[..end], sent), end);
            groups += 1;
        }
        assert!(groups >= 41);
    }
}

#[test]
fn relayout_counts_the_opening_marker_and_skips_redundant_restores_after_resize() {
    use crate::session::output::discard_grid;
    let encoder = TmuxOutput::new(ImageId::new(42).unwrap(), 65536);
    let anchor = Anchor {
        row: 14,
        column: 20,
    };
    // Widths 170 and 171 yield 765 and 769 bytes including both markers.
    for width in [2, 170, 171] {
        let old = CellRegion { width, ..panel(1) };
        let new = CellRegion { row: 2, ..old };
        let wire = encoder
            .relayout(old, new, None, anchor, Rendition::default(), None)
            .unwrap();
        assert_eq!(
            wire.contains(&b'f'),
            wire.len() > ROW_GROUP_BYTES,
            "width {width}"
        );
        let after_erase = encoder
            .erase(old, anchor, Rendition::default())
            .unwrap()
            .len()
            - UPDATE_END.len();
        let next_move =
            after_erase + wire[after_erase..].iter().position(|&b| b == b'H').unwrap() + 1;
        for sent in after_erase..=next_move {
            let mut bytes = wire.clone();
            let end = discard_grid(&mut bytes, sent);
            assert_eq!(
                bytes[sent..end].contains(&b'H'),
                sent == next_move,
                "width {width}, offset {sent}"
            );
        }
    }
}

fn checked_groups(wire: &[u8]) -> Vec<&str> {
    use crate::session::output::discard_grid;

    let text = std::str::from_utf8(wire).unwrap();
    let groups: Vec<_> = text.split_inclusive("\x1b[55;131f").collect();
    assert!(groups.len() > 1);
    let mut sent = 0;
    for group in &groups {
        assert!(group.len() <= ROW_GROUP_BYTES, "{}", group.len());
        sent += group.len();
        if sent == wire.len() {
            assert!(group.ends_with("\x1b[55;131H\x1b[?2026l"));
        } else {
            assert!(wire[sent..].starts_with(b"\x1b["));
            let mut revoked = wire.to_vec();
            let end = discard_grid(&mut revoked, sent);
            assert!(revoked[..end].ends_with(UPDATE_END));
            assert!(!revoked[sent..end].contains(&b'H'));
        }
    }
    groups
}

#[test]
fn wide_rows_resume_on_the_next_placeholder_column_without_repeating_marks() {
    let id = ImageId::new(0xfe010203).unwrap();
    let encoder = TmuxOutput::new(id, 65536);
    let anchor = Anchor {
        row: 54,
        column: 130,
    };
    let near = CellRegion {
        row: 0,
        column: 10,
        width: 180,
        height: 2,
    };
    let compact = TmuxOutput::new(ImageId::new(42).unwrap(), 65536)
        .placement(near, anchor, Rendition::default())
        .unwrap();
    assert_eq!(checked_groups(&compact).len(), 2);
    for width in [236, 1024] {
        let area = CellRegion {
            row: 9,
            column: 10,
            width,
            height: 1,
        };
        let wire = encoder
            .placement(area, anchor, Rendition::default())
            .unwrap();
        let mut cells = String::new();
        let mut column = area.column;
        for group in checked_groups(&wire) {
            let (_, body) = group
                .split_once(&format!("\x1b[10;{}H", column + 1))
                .unwrap();
            let glyphs = body.split_once('\x1b').unwrap().0;
            assert!(glyphs.starts_with('\u{10eeee}'));
            column += glyphs.matches('\u{10eeee}').count() as u16;
            cells.push_str(glyphs);
        }
        assert_eq!(
            cells,
            placeholder::row(id, 0, NonZeroU16::new(width).unwrap()).unwrap()
        );
    }
}

// Exercise cancellation of historical REP streams without a second placement
// encoder. Preserve every mark and checkpoint in the literal input.
fn repeat_fixture(literal: &[u8]) -> Vec<u8> {
    let text = std::str::from_utf8(literal).unwrap();
    if text.matches(placeholder::GLYPH).count() * GLYPH_BYTES <= ROW_GROUP_BYTES {
        return literal.to_vec();
    }
    let mut chars = text.chars().peekable();
    let mut compact = String::new();
    while let Some(ch) = chars.next() {
        compact.push(ch);
        if ch == placeholder::GLYPH {
            let mut copies = 0;
            while chars.next_if_eq(&ch).is_some() {
                copies += 1;
            }
            if copies > 1 {
                write!(compact, "\x1b[{copies}b").unwrap();
            } else if copies == 1 {
                compact.push(ch);
            }
        }
    }
    compact.into_bytes()
}

#[test]
fn repeated_runs_preserve_literal_cells_marks_and_expanded_write_boundaries() {
    // Only REP in this generated placement can end in 'b'. Expand from a
    // fresh unmarked cell, never from a mark, a cursor move or a prior REP.
    fn expand(wire: &[u8]) -> String {
        let mut expanded = String::new();
        for part in std::str::from_utf8(wire).unwrap().split_inclusive('b') {
            if let Some(command) = part.strip_suffix('b') {
                let (before, parameter) = command.rsplit_once("\x1b[").unwrap();
                assert!(before.ends_with(placeholder::GLYPH));
                let count: usize = parameter.parse().unwrap();
                assert!((1..=ROW_GROUP_BYTES / GLYPH_BYTES).contains(&count));
                expanded.push_str(before);
                expanded.extend(std::iter::repeat_n(placeholder::GLYPH, count));
            } else {
                expanded.push_str(part);
            }
        }
        expanded
    }

    let id = ImageId::new(0xfe010203).unwrap();
    let anchor = Anchor {
        row: 54,
        column: 130,
    };
    let literal = TmuxOutput::new(id, 65536);
    for width in (1..=crate::observation::MAX_COLUMNS).chain([1024]) {
        let area = CellRegion {
            width,
            height: 3,
            ..panel(1)
        };
        let original = literal
            .placement(area, anchor, Rendition::default())
            .unwrap();
        let expected: String = (0..area.height)
            .map(|row| placeholder::row(id, row, NonZeroU16::new(width).unwrap()).unwrap())
            .collect();
        let check = |bytes: &[u8]| {
            let text = std::str::from_utf8(bytes).unwrap();
            assert!(!text.contains('b'), "unexpected REP at width {width}");
            assert_eq!(
                text.chars().filter(|c| !c.is_ascii()).collect::<String>(),
                expected
            );
            assert!(
                text.split_inclusive("\x1b[55;131f")
                    .all(|group| group.len() <= ROW_GROUP_BYTES),
                "oversized group at width {width}"
            );
            let wire = repeat_fixture(bytes);
            assert_eq!(expand(&wire).as_bytes(), bytes, "width {width}");
            wire
        };
        let wire = check(&original);
        let old = CellRegion {
            row: area.row + area.height,
            ..area
        };
        let copy = literal
            .erase(panel(3), anchor, Rendition::default())
            .unwrap();
        for copy in [None, Some(copy.as_slice())] {
            let moved = literal
                .relayout(old, area, None, anchor, Rendition::default(), copy)
                .unwrap();
            check(&moved);
        }
        if usize::from(width) * GLYPH_BYTES * usize::from(area.height) <= ROW_GROUP_BYTES {
            assert_eq!(wire, original);
        } else {
            assert!(wire.len() < original.len());
        }
        let fits = |limit| TmuxOutput::new(id, limit).placement(area, anchor, Rendition::default());
        assert_eq!(fits(original.len()).unwrap(), original);
        assert!(matches!(
            fits(original.len() - 1),
            Err(Error::TransactionTooLarge)
        ));
    }
}

#[test]
fn resize_never_dispatches_a_partial_or_future_repeat() {
    use crate::session::output::discard_grid;
    let encoder = TmuxOutput::new(ImageId::new(42).unwrap(), 65536);
    let area = CellRegion {
        width: 236,
        height: 3,
        ..panel(1)
    };
    let wire = encoder
        .placement(
            area,
            Anchor {
                row: 54,
                column: 130,
            },
            Rendition::default(),
        )
        .unwrap();
    let repeated = repeat_fixture(&wire);
    assert!(repeated.contains(&b'b'));
    for wire in [wire, repeated] {
        for cut in 1..wire.len() {
            let mut revoked = wire.clone();
            let end = discard_grid(&mut revoked, cut);
            assert_eq!(revoked[..cut], wire[..cut]);
            let tail = &revoked[cut..end];
            assert!(!tail.contains(&b'b'), "cut {cut}");
            let mut boundary = crate::framing::StreamBoundary::with_sync_disabled();
            boundary.advance(&revoked[..end]);
            assert!(boundary.is_ground(), "cut {cut}");
            assert_eq!(
                boundary.synchronized_update(),
                crate::framing::SynchronizedUpdate::Disabled
            );
            assert!(std::str::from_utf8(&revoked[..end]).is_ok());
            assert_eq!(discard_grid(&mut revoked[..end], cut), end);
        }
    }
}

#[test]
fn alternating_rgb_fits_each_badge_title_and_restoration_group() {
    let mut bytes = String::from("\x1b[?1049h\x1b[0m\x1b[2J\x1b[38;2;121;122;123m\x1b[1;11H");
    let area = CellRegion {
        row: 0,
        column: 10,
        width: 64,
        height: 1,
    };
    for col in 0..area.width {
        write!(bytes, "\x1b[48;2;121;122;{}mA", 123 + col % 2).unwrap();
    }
    bytes.push_str("\x1b[55;131H");
    let mut trust = OwnedTrust::new_tmux(76, 157);
    trust.enable_tmux_badge_backup();
    let mut model = TerminalObservation::new_tmux(76, 157);
    trust.advance(bytes.as_bytes());
    model.advance_with_clock(bytes.as_bytes(), || std::time::Duration::ZERO);
    let (anchor, pen) = trust.tmux_cursor().unwrap();
    let backup = trust.tmux_backup(&model.view().unwrap(), area).unwrap();
    let encoder = TmuxOutput::new(ImageId::new(42).unwrap(), 65536);
    for (wire, glyph) in [
        (
            encoder
                .placement_bytes(area, anchor, pen, Some(&backup))
                .unwrap(),
            '\u{10eeee}',
        ),
        (
            encoder
                .title(&"B".repeat(64), &backup, anchor, pen)
                .unwrap(),
            'B',
        ),
        (backup.restore(anchor, pen), 'A'),
    ] {
        let mut column = area.column;
        for group in checked_groups(&wire) {
            assert!(group.contains(&format!("\x1b[1;{}H", column + 1)));
            column += group.matches(glyph).count() as u16;
        }
        assert_eq!(column, area.column + area.width);
    }
}
