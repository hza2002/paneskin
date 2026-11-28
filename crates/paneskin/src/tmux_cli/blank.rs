//! Verify actual default blank rows after the child clears its alternate screen
//! using an inherited, unknown background. Captured text stays in this worker.

use super::{Target, bounded_output};
use paneskin_runtime::TmuxBlankRequest;
use std::process::Command;

const STATE: &str = "#{pid} #{pane_id} #{pane_tty} #{pane_height} #{pane_width} #{cursor_y} #{cursor_x} #{alternate_on} #{pane_in_mode} #{origin_flag} #{synchronized_output_flag}";

impl Target {
    pub(super) fn blank(&self, request: &TmuxBlankRequest) -> bool {
        let area = request.region;
        let Some(end) = area.row.checked_add(area.height) else {
            return false;
        };
        if area.height == 0
            || area.width == 0
            || end > request.rows
            || area
                .column
                .checked_add(area.width)
                .is_none_or(|x| x > request.columns)
            || request.witness_row >= area.row
            || !request.witness.is_ascii_graphic()
        {
            return false;
        }
        let witness = request.witness_row.to_string();
        let mut command = Command::new("tmux");
        command.arg("-S").arg(&self.socket);
        let state = ["display-message", "-p", "-t", &self.pane, STATE];
        command
            .args(state)
            .arg(";")
            .args([
                "capture-pane",
                "-p",
                "-t",
                &self.pane,
                "-S",
                &witness,
                "-E",
                &witness,
            ])
            .arg(";")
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
            .arg(";")
            .args(state);
        let Ok(output) = bounded_output(command) else {
            return false;
        };
        let Some(tty) = self.tty.to_str() else {
            return false;
        };
        let expected = format!(
            "{} {} {} {} {} {} {} 1 0 0 0",
            self.server,
            self.pane,
            tty,
            request.rows,
            request.columns,
            request.cursor_row,
            request.cursor_column
        );
        verifies(&output, &expected, request)
    }
}

fn verifies(output: &str, expected: &str, request: &TmuxBlankRequest) -> bool {
    let mut lines = output.split_terminator('\n');
    if lines.next() != Some(expected) {
        return false;
    }
    let Some(header) = lines.next() else {
        return false;
    };
    // Only cross characters whose one-cell width is already admitted by the
    // adapter. Byte indexing would shift the header witness after a block logo.
    let mut chars = header.chars();
    for _ in 0..request.witness_column {
        if !matches!(chars.next(), Some(' '..='~' | '\u{2580}'..='\u{259f}')) {
            return false;
        }
    }
    if chars.next() != Some(request.witness) {
        return false;
    }
    for _ in 0..request.region.height {
        let Some(row) = lines.next() else {
            return false;
        };
        // tmux omits unallocated default blanks even with -N. Allocated nondefault
        // blanks emit SGR with -e. Checking entire rows also rejects styled runs
        // that started to the left of the proposed decoration.
        if row.len() > usize::from(request.columns) || !row.bytes().all(|b| b == b' ') {
            return false;
        }
    }
    lines.next() == Some(expected) && lines.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use paneskin_runtime::CellRegion;

    #[test]
    fn accepts_only_matching_witness_and_default_blank_rows() {
        let request = TmuxBlankRequest {
            version: 7,
            rows: 30,
            columns: 80,
            cursor_row: 25,
            cursor_column: 4,
            region: CellRegion {
                row: 5,
                column: 4,
                height: 2,
                width: 48,
            },
            witness_row: 0,
            witness_column: 3,
            witness: 'C',
        };
        let capture = "before\n▐█ Claude\n   \n\nbefore\n";
        assert!(verifies(capture, "before", &request));
        for changed in [
            capture.replace("Claude", "Zlaude"),
            capture.replace("▐", "界"),
            capture.replace("   ", "\x1b[48;5;12m   "),
            capture.replace("   ", "  x"),
            capture.replace("\n\nbefore", "\nbefore"),
            capture.replacen("before", "resized", 1),
            format!("{capture}unrelated\n"),
        ] {
            assert!(!verifies(&changed, "before", &request));
        }
    }
}
