//! Verify actual default blank rows after the child clears its alternate screen
//! using an inherited, unknown background. Return only bounded, verified header
//! cells to the session. Discard the rest of the captured text in this worker.

use super::{Target, bounded_output};
use paneskin_runtime::{CellRegion, TmuxBlankRequest, TmuxCapturedCell};
use std::process::Command;

// Bound a single raw parameter string before splitting or parsing it.
// The accumulated SGR parameter count is checked separately after resets.
const MAX_SGR_BYTES: usize = 80;
const STATE: &str = "#{pid} #{pane_id} #{pane_tty} #{pane_height} #{pane_width} #{cursor_y} #{cursor_x} #{alternate_on} #{pane_in_mode} #{origin_flag} #{synchronized_output_flag} #{insert_flag} #{wrap_flag} #{scroll_region_upper} #{scroll_region_lower} #{alternate-screen}#{?pane_grid_transaction,:#{pane_grid_transaction},}";

impl Target {
    pub(super) fn blank(
        &self,
        request: &TmuxBlankRequest,
    ) -> Option<(bool, Option<Vec<TmuxCapturedCell>>)> {
        if request.witness_row >= request.rows || !request.witness.is_ascii_graphic() {
            return None;
        }
        let witness = request.witness_row.to_string();
        let mut command = Command::new("tmux");
        command.arg("-S").arg(&self.socket);
        let state = ["display-message", "-p", "-t", &self.pane, STATE];
        let pending = ["capture-pane", "-pPC", "-t", &self.pane];
        command
            .args(state)
            .arg(";")
            .args(pending)
            .arg(";")
            .args([
                "capture-pane",
                "-peN",
                "-t",
                &self.pane,
                "-S",
                &witness,
                "-E",
                &witness,
            ])
            .arg(";");
        if let Some(area) = request.region {
            let end = area.row.checked_add(area.height)?;
            if area.height == 0
                || area.width == 0
                || end > request.rows
                || area.column.checked_add(area.width)? > request.columns
            {
                return None;
            }
            command
                .args([
                    "capture-pane",
                    "-peN",
                    "-t",
                    &self.pane,
                    "-S",
                    &area.row.to_string(),
                    "-E",
                    &(end - 1).to_string(),
                ])
                .arg(";");
        }
        if let Some(overlay) = request.overlay {
            TmuxCapturedCell::count_for(overlay)?;
            if overlay.column + overlay.width > request.columns
                || overlay.row + overlay.height > request.rows
            {
                return None;
            }
            // Capture each row independently so its SGR starts at the default.
            for row in overlay.row..overlay.row + overlay.height {
                let index = row.to_string();
                command
                    .args([
                        "capture-pane",
                        "-peN",
                        "-t",
                        &self.pane,
                        "-S",
                        &index,
                        "-E",
                        &index,
                    ])
                    .arg(";");
            }
        }
        command.args(pending).arg(";").args(state);
        let output = bounded_output(command).ok()?;
        let tty = self.tty.to_str()?;
        let mut expected = format!(
            "{} {} {} {} {} {} {} 1 0 0 0 0 1 0 {} 1",
            self.server,
            self.pane,
            tty,
            request.rows,
            request.columns,
            request.cursor_row,
            request.cursor_column,
            request.rows.checked_sub(1)?
        );
        if let Some(epoch) = self.layout.grid_epoch() {
            use std::fmt::Write as _;
            write!(expected, ":1.{epoch}").expect("write to string");
        }
        verifies(&output, &expected, request)
    }
}

fn verifies(
    output: &str,
    expected: &str,
    request: &TmuxBlankRequest,
) -> Option<(bool, Option<Vec<TmuxCapturedCell>>)> {
    let mut lines = output.split_terminator('\n');
    if lines.next() != Some(expected) || lines.next() != Some("") {
        return None;
    }
    let header = lines.next()?;
    // A plain-text capture loses charset and hyperlink evidence. Accept only a
    // one-cell glyph reached through rendition sequences we can interpret.
    let witness = CellRegion {
        row: request.witness_row,
        column: request.witness_column,
        width: 1,
        height: 1,
    };
    let mut cell = Vec::with_capacity(1);
    capture_row(header, witness, &mut cell)?;
    if cell.first()?.glyph != request.witness {
        return None;
    }
    let mut blank = request.region.is_some();
    for _ in 0..request.region.map_or(0, |area| area.height) {
        let row = lines.next()?;
        // tmux omits unallocated default blanks even with -N. Allocated nondefault
        // blanks emit SGR with -e. Checking entire rows also rejects styled runs
        // that started to the left of the proposed decoration.
        if row.len() > usize::from(request.columns) || !row.bytes().all(|b| b == b' ') {
            blank = false;
        }
    }
    let overlay = if let Some(area) = request.overlay {
        let mut cells = Some(Vec::new());
        for _ in 0..area.height {
            let row = lines.next()?;
            cells = cells.and_then(|mut cells| {
                capture_row(row, area, &mut cells)?;
                Some(cells)
            });
        }
        cells
    } else {
        None
    };
    (lines.next() == Some("") && lines.next() == Some(expected) && lines.next().is_none())
        .then_some((blank, overlay))
}

/// Accept only one-cell text and SGR that the runtime can restore. Keep a
/// bounded sequence of checked parameters since the last reset. Raw captured
/// terminal bytes never leave the observer.
fn capture_row(mut row: &str, area: CellRegion, cells: &mut Vec<TmuxCapturedCell>) -> Option<()> {
    let mut style = Vec::from([0]);
    for column in 0..area.column.checked_add(area.width)? {
        while let Some(csi) = row.strip_prefix("\x1b[") {
            let (params, rest) = csi.split_once('m')?;
            if params.len() > MAX_SGR_BYTES {
                return None;
            }
            let values = if params.is_empty() {
                vec![0]
            } else {
                params
                    .split(';')
                    .map(|s| {
                        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                            return None;
                        }
                        s.parse::<u16>().ok()
                    })
                    .collect::<Option<Vec<_>>>()?
            };
            append_checked(&values, &mut style)?;
            row = rest;
        }
        let glyph = row.chars().next()?;
        if !matches!(glyph, ' '..='~' | '\u{2580}'..='\u{259f}') {
            return None;
        }
        if column >= area.column {
            cells.push(TmuxCapturedCell {
                glyph,
                sgr: style.clone(),
            });
        }
        row = &row[glyph.len_utf8()..];
    }
    Some(())
}

fn append_checked(mut params: &[u16], style: &mut Vec<u16>) -> Option<()> {
    while !params.is_empty() {
        let count = match params {
            [0, ..] => {
                style.clear();
                1
            }
            [
                1..=4 | 7 | 9 | 22..=24 | 27 | 29 | 30..=37 | 39..=47 | 49 | 90..=97 | 100..=107,
                ..,
            ] => 1,
            [38 | 48, 2, 0..=255, 0..=255, 0..=255, ..] => 5,
            [38 | 48, 5, 0..=255, ..] => 3,
            _ => return None,
        };
        style.extend_from_slice(&params[..count]);
        if style.len() > TmuxCapturedCell::MAX_SGR_PARAMS {
            return None;
        }
        params = &params[count..];
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use paneskin_runtime::CellRegion;

    #[test]
    fn captures_only_supported_header_cells_and_keeps_zero_rgb_components() {
        let area = CellRegion {
            row: 1,
            column: 1,
            height: 1,
            width: 2,
        };
        let mut cells = Vec::new();
        capture_row(" \x1b[1;38;2;220;0;0m▐\x1b[0;2m█ next", area, &mut cells).unwrap();
        assert_eq!(cells[0].glyph, '▐');
        assert_eq!(cells[0].sgr, [0, 1, 38, 2, 220, 0, 0]);
        assert_eq!(cells[1].sgr, [0, 2]);
        for invalid in [
            "X界X",
            " \x1b[58;5;9mZZ",
            " \x1b]8;;x\x07ZZ",
            " ",
            " \x1b[38;2;256;0;0mZZ",
        ] {
            assert!(capture_row(invalid, area, &mut Vec::new()).is_none());
        }
    }

    #[test]
    fn verifies_header_style_without_a_decoration_capture() {
        let area = CellRegion {
            row: 1,
            column: 3,
            width: 2,
            height: 1,
        };
        let request = TmuxBlankRequest {
            version: 7,
            overlay: Some(area),
            rows: 30,
            columns: 80,
            cursor_row: 25,
            cursor_column: 4,
            region: None,
            witness_row: 1,
            witness_column: 5,
            witness: 'a',
        };
        let capture = "before\n\n▐█ Claude\n   Cl\n\nbefore\n";
        let (blank, cells) = verifies(capture, "before", &request).unwrap();
        assert!(!blank);
        assert_eq!(
            cells
                .unwrap()
                .iter()
                .map(|cell| cell.glyph)
                .collect::<String>(),
            "Cl"
        );
    }

    #[test]
    fn accepts_only_matching_witness_and_default_blank_rows() {
        let request = TmuxBlankRequest {
            version: 7,
            overlay: None,
            rows: 30,
            columns: 80,
            cursor_row: 25,
            cursor_column: 4,
            region: Some(CellRegion {
                row: 5,
                column: 4,
                height: 2,
                width: 48,
            }),
            witness_row: 0,
            witness_column: 3,
            witness: 'C',
        };
        let capture = "before\n\n▐█ Claude\n   \n\n\nbefore\n";
        assert!(matches!(
            verifies(capture, "before", &request),
            Some((true, _))
        ));
        for changed in [
            capture.replacen("before\n\n", "before\n\\033[\n", 1),
            capture.replace("\n\nbefore\n", "\n\\033]\nbefore\n"),
            capture.replace("Claude", "Zlaude"),
            capture.replace("Claude", "\x1b]8;;https://example.org\x07Claude"),
            capture.replace("Claude", "\x1b(0Claude"),
            capture.replace("▐", "界"),
            capture.replace("   ", "\x1b[48;5;12m   "),
            capture.replace("   ", "  x"),
            capture.replace("\n\nbefore", "\nbefore"),
            capture.replacen("before", "resized", 1),
            format!("{capture}unrelated\n"),
        ] {
            assert!(!matches!(
                verifies(&changed, "before", &request),
                Some((true, _))
            ));
        }
    }
}
