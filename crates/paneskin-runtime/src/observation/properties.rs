use super::*;

#[test]
fn deferred_resize_and_fragmented_writes_match_uninterrupted_replay() {
    let input = "\x1b[2;3Hbefore\x1b[6;3H中\x1b[7;5Hend".as_bytes();
    for split in 1..input.len() {
        let mut reference = TerminalObservation::new(10, 40);
        let mut delayed = TerminalObservation::new(10, 40);
        for model in [&mut reference, &mut delayed] {
            model.advance_with_clock(&input[..split], || Duration::ZERO);
        }
        reference.advance_with_clock(&input[split..], || Duration::ZERO);
        delayed.advance_with_clock(&input[split..], || MAX_ADVANCE_TIME);
        assert!(delayed.view().is_none());
        for model in [&mut reference, &mut delayed] {
            model.resize(12, 42);
            model.advance_with_clock(b"\x1b[11;2Hafter", || Duration::ZERO);
        }
        delayed.catch_up_with_clock(|| Duration::ZERO);
        assert_eq!(delayed.status(), reference.status(), "split={split}");
        let (actual, expected) = (delayed.view().unwrap(), reference.view().unwrap());
        assert_eq!(actual.cursor(), expected.cursor());
        for row in 0..expected.rows() {
            for column in 0..expected.columns() {
                assert_eq!(
                    actual.cell(row, column),
                    expected.cell(row, column),
                    "split={split}"
                );
            }
        }
    }
}

#[test]
fn interrupted_utf8_cannot_delay_mode_changes_behind_grid_work() {
    use SynchronizedUpdate::{Disabled, Enabled};

    for mode in [47, 1047, 1049] {
        for prefix in [b"\xc2".as_slice(), b"\xe4\xb8", b"\xf0\x9f\x99"] {
            for chunk in [1, 2, 7, PARSE_CHUNK] {
                let mut model = TerminalObservation::new_tmux(8, 16);
                // The framer sees committed bytes even when prediction has
                // no time left. Repeated sets must count as one entry.
                for (command, entries, sync) in [
                    ('h', 1, Enabled),
                    ('h', 1, Enabled),
                    ('l', 1, Disabled),
                    ('h', 2, Enabled),
                    ('l', 2, Disabled),
                ] {
                    let change = format!("\x1b[?{mode};2026{command}");
                    let bytes = [prefix, change.as_bytes()].concat();
                    for part in bytes.chunks(chunk) {
                        model.advance_with_clock(part, || MAX_ADVANCE_TIME);
                    }
                    assert!(model.has_pending());
                    assert_eq!(
                        (model.alternate_entries(), model.synchronized_update()),
                        (entries, sync),
                        "mode={mode} prefix={prefix:?} chunk={chunk} command={command}"
                    );
                }
                model.catch_up_with_clock(|| Duration::ZERO);
                assert!(!model.has_pending());
                assert_eq!(model.alternate_entries(), 2);
                assert_eq!(model.synchronized_update(), Disabled);
            }
        }
    }
}
