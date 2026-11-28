//! Bounded native text for an already authorized owned surface.

use std::fmt::Write as _;

use super::owned_trust::{Anchor, CellRegion, CopyCursor};

pub struct OwnedCopy {
    /// Rows reserved around the hero and copy.
    pub padding_top: u16,
    pub padding_bottom: u16,
    pub gap: u16,
    pub rows: u16,
    pub sample: Box<dyn Fn(u64, bool, CellRegion) -> Option<OwnedCopyFrame>>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct OwnedCopyFrame {
    pub lines: Vec<OwnedCopyLine>,
    pub next_change_us: Option<u64>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct OwnedCopyLine {
    pub row: u16,
    pub column: u16,
    pub spans: Vec<OwnedCopySpan>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct OwnedCopySpan {
    pub text: String,
    pub foreground: [u8; 3],
    pub bold: bool,
}

#[derive(Eq, PartialEq)]
pub(super) struct Draw {
    pub footprint: CellRegion,
    text: String,
    clear: String,
    scratch: Anchor,
}

impl Draw {
    pub fn sample(frame: OwnedCopyFrame, area: CellRegion, screen_columns: u16) -> Option<Self> {
        let mut text = String::from("\x1b[?2026h");
        let mut clear = String::from("\x1b[?2026h\x1b[0m");
        let mut left = u16::MAX;
        let mut right = 0;
        let mut top = u16::MAX;
        let mut bottom = 0;
        let mut visible = false;
        if frame.lines.is_empty() || frame.lines.len() > usize::from(area.height.min(8)) {
            return None;
        }
        for line in frame.lines {
            if line.row < area.row
                || line.row >= area.row.checked_add(area.height)?
                || line.column < area.column
                || (bottom != 0 && line.row < bottom)
                || line.spans.len() > 256
            {
                return None;
            }
            let mut end = line.column;
            let bytes = line
                .spans
                .iter()
                .try_fold(0usize, |total, span| total.checked_add(span.text.len()))?;
            if bytes > 256 {
                return None;
            }
            for span in &line.spans {
                for glyph in span.text.chars() {
                    let width = match glyph {
                        ' '..='~' | '·' | '─' => 1,
                        '\u{4e00}'..='\u{9fff}' | '，' => 2,
                        _ => return None,
                    };
                    visible |= glyph != ' ';
                    end = end.checked_add(width)?;
                }
            }
            if end == line.column
                || end > area.column.checked_add(area.width)?
                || end >= screen_columns
            {
                return None;
            }
            left = left.min(line.column);
            right = right.max(end);
            top = top.min(line.row);
            bottom = line.row.checked_add(1)?;
            cup(&mut text, line.row, line.column);
            cup(&mut clear, line.row, line.column);
            write!(clear, "\x1b[{}X", end - line.column).ok()?;
            for span in line.spans {
                let [r, g, b] = span.foreground;
                let bold = u8::from(span.bold);
                write!(text, "\x1b[0;{bold};38;2;{r};{g};{b}m{}", span.text).ok()?;
            }
        }
        if !visible {
            return None;
        }
        // Reserve two known blank cells for restoring the application's
        // REP source. Keep them inside the same protected copy footprint.
        const SCRATCH_WIDTH: u16 = 2;
        let area_right = area.column.checked_add(area.width)?;
        let scratch_column = if let Some(end) = right.checked_add(SCRATCH_WIDTH)
            && end <= area_right
            && end < screen_columns
        {
            let column = right;
            right = end;
            column
        } else {
            left = left
                .checked_sub(SCRATCH_WIDTH)
                .filter(|&col| col >= area.column)?;
            left
        };
        Some(Self {
            footprint: CellRegion {
                column: left,
                row: top,
                width: right.checked_sub(left)?,
                height: bottom.checked_sub(top)?,
            },
            text,
            clear,
            scratch: Anchor {
                row: top,
                column: scratch_column,
            },
        })
    }

    pub fn bytes(&self, cursor: CopyCursor, remove: bool) -> Vec<u8> {
        let mut text = if remove {
            self.clear.clone()
        } else {
            self.text.clone()
        };
        if !remove {
            text.push_str("\x1b[0m");
            cup(&mut text, self.scratch.row, self.scratch.column);
            text.push(cursor.previous_print);
            cup(&mut text, self.scratch.row, self.scratch.column);
            text.push_str("\x1b[2X");
        }
        cursor.rendition.restore(&mut text);
        cup(&mut text, cursor.anchor.row, cursor.anchor.column);
        text.push_str("\x1b[?2026l");
        text.into_bytes()
    }
}

fn cup(out: &mut String, row: u16, column: u16) {
    write!(out, "\x1b[{};{}H", row + 1, column + 1).expect("String writes succeed");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_restores_app_repeat_character_in_blank_scratch() {
        let area = CellRegion {
            row: 4,
            column: 10,
            width: 4,
            height: 1,
        };
        let draw = Draw::sample(
            OwnedCopyFrame {
                lines: vec![OwnedCopyLine {
                    row: area.row,
                    column: area.column,
                    spans: vec![OwnedCopySpan {
                        text: "OK".into(),
                        foreground: [255; 3],
                        bold: false,
                    }],
                }],
                next_change_us: None,
            },
            area,
            80,
        )
        .unwrap();
        assert_eq!(draw.footprint, area);
        let mut trust = super::super::owned_trust::OwnedTrust::new(24, 80);
        trust.advance("\x1b[?1049h\x1b[?2026l\x1b[2J\x1b[3;5H古\x1b[3;5H".as_bytes());
        let bytes = draw.bytes(trust.copy_cursor().unwrap(), false);
        assert!(bytes.ends_with(
            "\x1b[0m\x1b[5;13H古\x1b[5;13H\x1b[2X\x1b[0m\x1b[3;5H\x1b[?2026l".as_bytes()
        ));
    }
}
