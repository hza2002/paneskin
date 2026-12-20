//! Bounded native text for an already authorized owned surface.

use std::fmt::Write as _;

use super::output::{
    BEGIN_UPDATE, MAX_CUP_BYTES, MAX_RGB_BYTES, ROW_GROUP_BYTES, UPDATE_END, cup, finish_at_cursor,
    return_to_anchor,
};
use super::owned_trust::{Anchor, CellRegion, CopyCursor, Rendition};

const TMUX_COPY_PEN: &str = "\x1b[27;49m";
// restore_copy sets intensity, inverse and both colors. Each span is
// at most a single line of text plus its own foreground and weight.
const COPY_TRAILER: usize =
    b"\x1b[22m\x1b[1m\x1b[2m\x1b[27m".len() + 2 * MAX_RGB_BYTES + MAX_CUP_BYTES + UPDATE_END.len();
const GROUP_OVERHEAD: usize = BEGIN_UPDATE.len() + TMUX_COPY_PEN.len() + COPY_TRAILER;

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

impl OwnedCopyLine {
    /// Maximum total UTF-8 bytes in a row, independent of styling. A line
    /// may style every byte separately, but empty spans cannot buy more work.
    pub const MAX_BYTES: usize = 256;

    /// Only glyphs whose standalone cursor advance the copy writer supports.
    /// Measure with this same rule before reserving any space for text.
    pub fn glyph_columns(glyph: char) -> Option<u16> {
        match glyph {
            ' '..='~' | '·' | '─' => Some(1),
            '\u{4e00}'..='\u{9fff}' | '，' => Some(2),
            _ => None,
        }
    }
}

// Keep encoding work bounded even when the available region is very tall.
// A complete span (including its pen) must fit after a cursor checkpoint.
const MAX_COPY_LINES: usize = 8;
const MAX_SPAN_PEN: usize = b"\x1b[22;1;38;2;255;255;255m".len();
const _: () = assert!(
    GROUP_OVERHEAD + MAX_CUP_BYTES + MAX_SPAN_PEN + OwnedCopyLine::MAX_BYTES <= ROW_GROUP_BYTES
);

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
    tmux_breaks: Vec<usize>,
    scratch: Option<Anchor>,
}

impl Draw {
    /// Bound the styled text separately from erasing an earlier footprint.
    /// Each nonempty span consumes at least one display column. A checkpoint
    /// needs two CUPs and occurs only when another complete span cannot fit.
    pub(super) fn tmux_text_bound(columns: u16, rows: u16) -> usize {
        const MAX_SPAN: usize = MAX_CUP_BYTES + MAX_SPAN_PEN + OwnedCopyLine::MAX_BYTES;
        const MIN_BODY: usize = ROW_GROUP_BYTES - GROUP_OVERHEAD - MAX_CUP_BYTES - MAX_SPAN;
        let spans = usize::from(columns).min(OwnedCopyLine::MAX_BYTES);
        let line = MAX_CUP_BYTES + spans * MAX_SPAN_PEN + OwnedCopyLine::MAX_BYTES;
        let text = line * usize::from(rows).min(MAX_COPY_LINES);
        GROUP_OVERHEAD + text + (text / MIN_BODY) * 2 * MAX_CUP_BYTES
    }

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
        let mut tmux_breaks = Vec::new();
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
        if frame.lines.is_empty()
            || frame.lines.len() > MAX_COPY_LINES.min(usize::from(area.height))
        {
            return None;
        }
        for line in frame.lines {
            if line.row < area.row
                || line.row >= area.row.checked_add(area.height)?
                || line.column < area.column
                || line.column >= screen_columns
                || (bottom != 0 && line.row < bottom)
                || line.spans.len() > OwnedCopyLine::MAX_BYTES
            {
                return None;
            }
            let mut end = line.column;
            let bytes = line
                .spans
                .iter()
                .try_fold(0usize, |total, span| total.checked_add(span.text.len()))?;
            if bytes > OwnedCopyLine::MAX_BYTES {
                return None;
            }
            let row_start = text.len();
            let mut span_start = row_start;
            cup(&mut text, line.row, line.column);
            for span in line.spans {
                if !restore_repeat_source && span.text.is_empty() {
                    continue;
                }
                let column = end;
                for glyph in span.text.chars() {
                    let width = OwnedCopyLine::glyph_columns(glyph)?;
                    visible |= glyph != ' ';
                    end = end.checked_add(width)?;
                }
                if end >= screen_columns {
                    return None;
                }
                let [r, g, b] = span.foreground;
                if restore_repeat_source {
                    let bold = u8::from(span.bold);
                    write!(text, "\x1b[0;{bold};38;2;{r};{g};{b}m{}", span.text).ok()?;
                } else {
                    let bold = if span.bold { "1;" } else { "" };
                    write!(text, "\x1b[22;{bold}38;2;{r};{g};{b}m{}", span.text).ok()?;
                    if text.len() - tmux_breaks.last().copied().unwrap_or(0) + GROUP_OVERHEAD
                        > ROW_GROUP_BYTES
                    {
                        // A line already starts with CUP. A new group inside
                        // it must resume at the next span's display column.
                        if span_start != row_start {
                            let mut resume = String::new();
                            cup(&mut resume, line.row, column);
                            text.insert_str(span_start, &resume);
                        }
                        tmux_breaks.push(span_start);
                    }
                    span_start = text.len();
                }
            }
            if end == line.column || end > area.column.checked_add(area.width)? {
                return None;
            }
            left = left.min(line.column);
            right = right.max(end);
            top = top.min(line.row);
            bottom = line.row.checked_add(1)?;
            cup(&mut clear, line.row, line.column);
            write!(clear, "\x1b[{}X", end - line.column).ok()?;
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
            tmux_breaks,
            scratch,
        })
    }

    pub fn bytes(&self, cursor: CopyCursor, remove: bool) -> Vec<u8> {
        let mut text = String::from(BEGIN_UPDATE);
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
        let mut text = String::from(BEGIN_UPDATE);
        if let Some(previous) = previous {
            text.push_str(&previous.clear);
        }
        text.push_str(TMUX_COPY_PEN);
        let after_clear = text.len();
        let mut first_end = None;
        let mut start = 0;
        for &end in &self.tmux_breaks {
            text.push_str(&self.text[start..end]);
            return_to_anchor(&mut text, anchor);
            first_end.get_or_insert(text.len());
            start = end;
        }
        text.push_str(&self.text[start..]);
        rendition.restore_copy(&mut text);
        let mut bytes = finish_at_cursor(text, anchor);
        // Only a previous clear can enlarge the first group. Count its
        // actual trailer so a short application pen can still fit.
        if first_end.unwrap_or(bytes.len()) > ROW_GROUP_BYTES {
            let mut checkpoint = String::new();
            return_to_anchor(&mut checkpoint, anchor);
            bytes.splice(after_clear..after_clear, checkpoint.bytes());
        }
        bytes
    }
}

fn finish(mut text: String, anchor: Anchor, rendition: Rendition) -> Vec<u8> {
    rendition.restore(&mut text);
    finish_at_cursor(text, anchor)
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
    #[test]
    fn tmux_span_groups_resume_at_display_columns_and_restore_the_pen() {
        use super::super::owned_trust::OwnedTrust;

        let mut trust = OwnedTrust::new_tmux(24, 160);
        let initial = b"\x1b[?1049h\x1b[0;1;3;7;31;44m\x1b[20;15H";
        trust.advance(initial);
        let (anchor, pen) = trust.tmux_cursor().unwrap();
        let area = CellRegion {
            row: 3,
            column: 6,
            width: 130,
            height: 3,
        };
        let glyphs = ["中", " ", "f", "·", "─", "，"];
        let frame = OwnedCopyFrame {
            lines: [3, 5]
                .map(|row| OwnedCopyLine {
                    row,
                    column: 7 + row,
                    spans: (0..84)
                        .map(|i| OwnedCopySpan {
                            text: glyphs[i % glyphs.len()].into(),
                            foreground: [123, 234, i as u8],
                            bold: i % 2 == 0,
                        })
                        .collect(),
                })
                .into(),
            next_change_us: None,
        };
        let draw = Draw::sample_tmux(frame, area, 160).unwrap();
        for previous in [None, Some(&draw)] {
            let bytes = draw.tmux_bytes(previous, anchor, pen);
            let mut terminal =
                vt100::Parser::new(24u16.try_into().unwrap(), 160u16.try_into().unwrap(), 0);
            terminal.process(initial);
            let mut groups = 0;
            for group in std::str::from_utf8(&bytes)
                .unwrap()
                .split_inclusive("\x1b[20;15f")
            {
                assert!(group.len() <= ROW_GROUP_BYTES);
                terminal.process(group.as_bytes());
                assert_eq!(terminal.screen().cursor_position(), (19, 14));
                groups += 1;
            }
            assert!(groups > 1);
            let screen = terminal.screen();
            assert!(screen.bold() && screen.inverse() && screen.italic());
            assert_eq!(screen.fgcolor(), vt100::Color::Idx(1));
            assert_eq!(screen.bgcolor(), vt100::Color::Idx(4));
            for row in [3, 5] {
                let mut column = 7 + row;
                for (i, &glyph) in glyphs.iter().cycle().take(84).enumerate() {
                    let cell = screen.cell(row, column).unwrap();
                    assert_eq!(cell.contents(), glyph);
                    assert_eq!(cell.fgcolor(), vt100::Color::Rgb(123, 234, i as u8));
                    assert_eq!(cell.bgcolor(), vt100::Color::Default);
                    assert_eq!(cell.bold(), i % 2 == 0);
                    assert!(cell.italic() && !cell.inverse());
                    column += if matches!(glyph, "中" | "，") { 2 } else { 1 };
                }
            }
        }
    }

    #[test]
    fn prior_clear_only_adds_a_checkpoint_when_the_encoded_group_no_longer_fits() {
        let area = CellRegion {
            row: 1,
            column: 5,
            width: 256,
            height: 3,
        };
        let anchor = Anchor { row: 8, column: 1 };
        for width in 1..=area.width {
            let frame = OwnedCopyFrame {
                lines: (1..=3)
                    .map(|row| OwnedCopyLine {
                        row,
                        column: area.column,
                        spans: vec![OwnedCopySpan {
                            text: "A".repeat(usize::from(width)),
                            foreground: [255; 3],
                            bold: false,
                        }],
                    })
                    .collect(),
                next_change_us: None,
            };
            let draw = Draw::sample_tmux(frame, area, 300).unwrap();
            let current = draw.tmux_bytes(None, anchor, Rendition::default());
            if !current.contains(&b'f') {
                let replacement = draw.tmux_bytes(Some(&draw), anchor, Rendition::default());
                assert_eq!(
                    replacement.contains(&b'f'),
                    current.len() + draw.clear.len() > ROW_GROUP_BYTES
                );
            }
        }
    }
}
