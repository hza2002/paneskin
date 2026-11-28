//! Bounded native text for an already authorized owned surface.

use std::fmt::Write as _;

use super::owned_trust::{Anchor, CellRegion, CopyCursor, Rendition};

const UPDATE_START: &str = "\x1b[?2026h";

pub struct OwnedCopy {
    /// Rows reserved around the hero and copy.
    pub padding_top: u16,
    pub padding_bottom: u16,
    pub gap: u16,
    pub rows: u16,
    pub minimum_columns: u16,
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
    scratch: Option<Anchor>,
}

impl Draw {
    pub fn sample(frame: OwnedCopyFrame, area: CellRegion, screen_columns: u16) -> Option<Self> {
        Self::sample_impl(frame, area, screen_columns, true)
    }

    pub fn sample_tmux(
        frame: OwnedCopyFrame,
        area: CellRegion,
        screen_columns: u16,
    ) -> Option<Self> {
        Self::sample_impl(frame, area, screen_columns, false)
    }

    fn sample_impl(
        frame: OwnedCopyFrame,
        area: CellRegion,
        screen_columns: u16,
        restore_repeat_source: bool,
    ) -> Option<Self> {
        let mut text = String::new();
        let mut clear = String::from(if restore_repeat_source {
            "\x1b[0m"
        } else {
            "\x1b[49m"
        });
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
                if restore_repeat_source {
                    let bold = u8::from(span.bold);
                    write!(text, "\x1b[0;{bold};38;2;{r};{g};{b}m{}", span.text).ok()?;
                } else {
                    let bold = if span.bold { "1;" } else { "" };
                    write!(text, "\x1b[22;{bold}38;2;{r};{g};{b}m{}", span.text).ok()?;
                }
            }
        }
        if !visible {
            return None;
        }
        // Reserve two known blank cells for restoring the application's
        // REP source. Keep them inside the same protected copy footprint.
        const SCRATCH_WIDTH: u16 = 2;
        let area_right = area.column.checked_add(area.width)?;
        let scratch = if restore_repeat_source {
            let column = if let Some(end) = right.checked_add(SCRATCH_WIDTH)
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
            Some(Anchor { row: top, column })
        } else {
            None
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
            scratch,
        })
    }

    pub fn bytes(&self, cursor: CopyCursor, remove: bool) -> Vec<u8> {
        let mut text = String::from(UPDATE_START);
        text.push_str(if remove { &self.clear } else { &self.text });
        if !remove && let Some(scratch) = self.scratch {
            text.push_str("\x1b[0m");
            cup(&mut text, scratch.row, scratch.column);
            text.push(cursor.previous_print);
            cup(&mut text, scratch.row, scratch.column);
            text.push_str("\x1b[2X");
        }
        finish(text, cursor.anchor, cursor.rendition)
    }

    /// The tmux caller proves an application CUP boundary, which clears the
    /// stored repeat source before either the draw or its restoration CUP.
    pub fn tmux_bytes(
        &self,
        previous: Option<&Self>,
        anchor: Anchor,
        rendition: Rendition,
    ) -> Vec<u8> {
        debug_assert!(self.scratch.is_none());
        let mut text = String::from(UPDATE_START);
        if let Some(previous) = previous {
            text.push_str(&previous.clear);
        }
        text.push_str("\x1b[27;49m");
        text.push_str(&self.text);
        rendition.restore_copy(&mut text);
        finish_at_cursor(text, anchor)
    }
}

fn finish(mut text: String, anchor: Anchor, rendition: Rendition) -> Vec<u8> {
    rendition.restore(&mut text);
    finish_at_cursor(text, anchor)
}

fn finish_at_cursor(mut text: String, anchor: Anchor) -> Vec<u8> {
    cup(&mut text, anchor.row, anchor.column);
    text.push_str("\x1b[?2026l");
    text.into_bytes()
}

fn cup(out: &mut String, row: u16, column: u16) {
    write!(out, "\x1b[{};{}H", row + 1, column + 1).expect("String writes succeed");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tmux_copy_erases_the_previous_draw_before_repositioned_text() {
        let area = CellRegion {
            row: 4,
            column: 10,
            width: 12,
            height: 1,
        };
        let sample = |column, text: &str| {
            Draw::sample_tmux(
                OwnedCopyFrame {
                    lines: vec![OwnedCopyLine {
                        row: area.row,
                        column,
                        spans: vec![OwnedCopySpan {
                            text: text.into(),
                            foreground: [255; 3],
                            bold: false,
                        }],
                    }],
                    next_change_us: None,
                },
                area,
                80,
            )
            .unwrap()
        };
        let old = sample(10, "Hello");
        let new = sample(16, "Hi");
        let anchor = Anchor { row: 2, column: 4 };
        assert_eq!(
            new.tmux_bytes(Some(&old), anchor, Rendition::default()),
            concat!(
                "\x1b[?2026h\x1b[49m\x1b[5;11H\x1b[5X",
                "\x1b[27;49m\x1b[5;17H\x1b[22;38;2;255;255;255mHi",
                "\x1b[22m\x1b[27m\x1b[39m\x1b[49m\x1b[3;5H\x1b[?2026l"
            )
            .as_bytes()
        );
    }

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
