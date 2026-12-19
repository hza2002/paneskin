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
