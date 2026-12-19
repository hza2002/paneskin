//! Cells that can be restored exactly enough to cover a recognized mark.
//! The strict pane parser calls this only for modeled screen operations.

use std::fmt::Write;

use super::{
    Anchor, CellRegion, Color, MAX_CELLS, PenProof, PredictionView, Rendition, captured_style,
};
use crate::session::TmuxCapturedCell;
use crate::session::output::{
    MAX_CUP_BYTES, MAX_RGB_BYTES, ROW_GROUP_BYTES, UPDATE_END, UPDATE_START, return_to_anchor,
};

const UNKNOWN: u8 = u8::MAX;
const ERASED_UNKNOWN: u8 = UNKNOWN - 1;
const MAX_STYLES: usize = 64;
const MAX_BADGE_CELLS: usize = 128;
const WORK_PER_BATCH: usize = 4 * MAX_CELLS;

// A shared palette keeps memory bounded even with MAX_CELLS in each session.
#[derive(Clone, Copy)]
struct Cell {
    glyph: char,
    style: u8,
}

impl Cell {
    const UNKNOWN: Self = Self {
        glyph: '\0',
        style: UNKNOWN,
    };
    const BLANK: Self = Self {
        glyph: '\0',
        style: 0,
    };
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CellStyle {
    rendition: Rendition,
    written: PenProof,
    exact: bool,
}

impl CellStyle {
    fn recorded(rendition: Rendition, written: PenProof) -> Self {
        Self {
            rendition,
            written,
            exact: written == PenProof::FULL,
        }
    }
}

pub(super) struct Grid {
    columns: u16,
    cells: Vec<Cell>,
    styles: Vec<CellStyle>,
    recent_style: u8,
    work_left: usize,
    valid: bool,
    has_known_cells: bool,
}

impl Grid {
    pub fn new(rows: u16, columns: u16) -> Self {
        Self {
            columns,
            cells: vec![Cell::UNKNOWN; usize::from(rows) * usize::from(columns)],
            styles: vec![CellStyle::recorded(Rendition::default(), PenProof::FULL)],
            recent_style: 0,
            work_left: WORK_PER_BATCH,
            valid: true,
            has_known_cells: false,
        }
    }

    pub fn start_batch(&mut self) {
        self.work_left = WORK_PER_BATCH;
    }

    fn charge(&mut self, cells: usize) -> bool {
        let Some(left) = self.work_left.checked_sub(cells) else {
            self.work_left = 0;
            self.valid = false;
            return false;
        };
        self.work_left = left;
        true
    }

    fn style(&mut self, style: CellStyle) -> u8 {
        if self.styles[usize::from(self.recent_style)] == style {
            return self.recent_style;
        }
        let index = if let Some(index) = self.styles.iter().position(|&value| value == style) {
            index
        } else if self.styles.len() < MAX_STYLES {
            let index = self.styles.len();
            self.styles.push(style);
            index
        } else {
            return UNKNOWN;
        };
        self.recent_style = index as u8;
        self.recent_style
    }

    pub fn clear(&mut self) {
        if !self.charge(self.cells.len()) {
            return;
        }
        self.valid = true;
        self.has_known_cells = true;
        self.cells.fill(Cell::BLANK);
        self.styles.truncate(1);
        self.recent_style = 0;
    }

    pub fn forget_row(&mut self, row: u16) {
        if !self.charge(usize::from(self.columns)) {
            return;
        }
        let start = self.offset(row, 0);
        self.cells[start..start + usize::from(self.columns)].fill(Cell::UNKNOWN);
    }

    pub fn forget(&mut self) {
        if !self.has_known_cells || !self.charge(self.cells.len()) {
            return;
        }
        self.has_known_cells = false;
        self.cells.fill(Cell::UNKNOWN);
        self.styles.truncate(1);
        self.recent_style = 0;
    }

    pub fn print(
        &mut self,
        row: u16,
        column: u16,
        glyph: char,
        style: Option<(Rendition, PenProof)>,
    ) {
        if !self.valid || !self.charge(1) {
            return;
        }
        let style = style.map_or(UNKNOWN, |(rendition, proof)| {
            self.style(CellStyle::recorded(rendition, proof))
        });
        self.has_known_cells |= style != UNKNOWN;
        let offset = self.offset(row, column);
        self.cells[offset] = Cell { glyph, style };
    }

    /// tmux BCE copies the background color from the current rendition and
    /// creates a fresh blank cell with all other attributes at defaults.
    pub fn erase(&mut self, row: u16, from: u16, to: u16, background: Option<Color>) {
        if !self.valid || !self.charge(usize::from(to - from)) {
            return;
        }
        let style = background.map_or(ERASED_UNKNOWN, |background| {
            self.style(CellStyle::recorded(
                Rendition {
                    background,
                    ..Rendition::default()
                },
                PenProof::FULL,
            ))
        });
        self.has_known_cells = true;
        let start = self.offset(row, from);
        let end = self.offset(row, to);
        self.cells[start..end].fill(Cell { glyph: '\0', style });
    }

    pub fn import_capture(
        &mut self,
        view: &PredictionView<'_>,
        area: CellRegion,
        capture: &[TmuxCapturedCell],
    ) -> bool {
        let count = usize::from(area.width) * usize::from(area.height);
        if !self.valid || count == 0 || count > MAX_BADGE_CELLS || count != capture.len() {
            return false;
        }
        let mut cells = Vec::with_capacity(count);
        for (i, observed) in capture.iter().enumerate() {
            let row = area.row + i as u16 / area.width;
            let col = area.column + i as u16 % area.width;
            let Some(cell) = view.cell(row, col) else {
                return false;
            };
            let mut buf = [0; 4];
            if cell.width != 1 || cell.text != observed.glyph.encode_utf8(&mut buf) {
                return false;
            }
            let Some(style) = captured_style(&observed.sgr) else {
                return false;
            };
            let index = self.style(CellStyle::recorded(style, PenProof::FULL));
            if index == UNKNOWN {
                return false;
            }
            cells.push((
                self.offset(row, col),
                Cell {
                    glyph: observed.glyph,
                    style: index,
                },
            ));
        }
        for (offset, cell) in cells {
            self.cells[offset] = cell;
        }
        self.has_known_cells = true;
        true
    }

    pub fn merge_capture(
        &mut self,
        view: &PredictionView<'_>,
        area: CellRegion,
        capture: &[TmuxCapturedCell],
    ) -> bool {
        let Some(offsets) = self.checked_area(view, area) else {
            return false;
        };
        if self.columns != view.columns() || offsets.len() != capture.len() {
            return false;
        }
        let merged: Option<Vec<_>> = offsets
            .iter()
            .zip(capture)
            .map(|(&offset, observed)| {
                let cell = self.cells[offset];
                let expected = if cell.glyph == '\0' { ' ' } else { cell.glyph };
                if expected != observed.glyph || observed.sgr.len() > 64 {
                    return None;
                }
                let rendition = captured_style(&observed.sgr)?;
                let written = if cell.style == ERASED_UNKNOWN {
                    let without_bg = Rendition {
                        background: rendition.background,
                        ..Rendition::default()
                    };
                    if rendition != without_bg {
                        return None;
                    }
                    PenProof::FULL
                } else {
                    let style = self.styles.get(usize::from(cell.style))?;
                    if !style.rendition.matches_components(rendition, style.written) {
                        return None;
                    }
                    style.written
                };
                Some(CellStyle {
                    rendition,
                    written,
                    exact: true,
                })
            })
            .collect();
        let Some(merged) = merged else {
            return false;
        };
        for (offset, style) in offsets.into_iter().zip(merged) {
            let index = self.style(style);
            if index == UNKNOWN {
                return false;
            }
            self.cells[offset].style = index;
        }
        true
    }

    pub fn snapshot(
        &self,
        view: &PredictionView<'_>,
        area: CellRegion,
        pen: PenProof,
    ) -> Option<Backup> {
        let offsets = self.checked_area(view, area)?;
        let mut bytes = String::new();
        // A partially known pen can need separate controls for intensity,
        // inverse, italic, underline, strike and both RGB colors.
        const MAX_PEN: usize =
            b"\x1b[22m\x1b[1m\x1b[2m\x1b[27m\x1b[23m\x1b[24m\x1b[29m".len() + 2 * MAX_RGB_BYTES;
        const OVERHEAD: usize = UPDATE_START.len() + UPDATE_END.len() + MAX_CUP_BYTES + MAX_PEN;
        let mut group_ends = Vec::new();
        let mut backgrounds = Vec::with_capacity(offsets.len());
        for (index, offset) in offsets.into_iter().enumerate() {
            let cell = self.cells[offset];
            let tracked = self.styles.get(usize::from(cell.style))?;
            let style = tracked.rendition;
            let cell_start = bytes.len();
            cup(
                &mut bytes,
                area.row + index as u16 / area.width,
                area.column + index as u16 % area.width,
            );
            if cell.glyph == '\0' {
                // tmux ECH sets only the background of a newly blank cell.
                style.restore_components(
                    &mut bytes,
                    if pen == PenProof::FULL {
                        pen
                    } else {
                        PenProof(PenProof::BACKGROUND)
                    },
                );
                bytes.push_str("\x1b[X");
                backgrounds.push(Some(style.background));
            } else {
                // Unknown fields in the glyph and current pen are inherited
                // from the same application entry state. Leave them in place.
                // If an original unknown was since set by the app, require an
                // independent exact observation of the historical glyph.
                if !tracked.written.subset_of(pen)
                    || (!tracked.exact && !pen.subset_of(tracked.written))
                {
                    return None;
                }
                style.restore_components(&mut bytes, pen);
                bytes.push(cell.glyph);
                let color_known = tracked.exact
                    || (tracked.written.colors() && tracked.written.has(PenProof::INVERSE));
                backgrounds.push(if color_known {
                    if style.inverse {
                        match style.foreground {
                            // The terminal's default foreground is not its
                            // default background and cannot be copied by SGR.
                            Color::Default => None,
                            Color::Ansi(code) => Some(Color::Ansi(code + 10)),
                            color => Some(color),
                        }
                    } else {
                        Some(style.background)
                    }
                } else {
                    None
                });
            }
            // Every cell starts with its own CUP. Record only actual splits
            // because the restoring anchor is not known until withdrawal.
            if bytes.len() - group_ends.last().copied().unwrap_or(0) + OVERHEAD > ROW_GROUP_BYTES {
                group_ends.push(cell_start);
            }
        }
        Some(Backup {
            area,
            bytes,
            group_ends,
            backgrounds,
            ambient: None,
            pen,
        })
    }

    /// One immediately adjacent blank column is a panel witness, provided
    /// its exact color is uniform over the badge height. Disagreeing proven
    /// columns indicate a panel edge, so retain the original cell colors.
    pub fn use_panel_background(&self, view: &PredictionView<'_>, backup: &mut Backup) {
        let area = backup.area;
        let right = area.column + area.width;
        let mut ambient = None::<(Color, CellRegion)>;
        for column in [
            area.column.checked_sub(1),
            (right < self.columns).then_some(right),
        ]
        .into_iter()
        .flatten()
        {
            let seam = CellRegion {
                column,
                width: 1,
                ..area
            };
            let Some(offsets) = self.checked_area(view, seam) else {
                continue;
            };
            let mut colors = offsets.into_iter().map(|offset| {
                let cell = self.cells[offset];
                let style = self.styles.get(usize::from(cell.style))?;
                // Only ordinary background is a useful witness. A reversed
                // or styled printed blank can be part of another element.
                let blank = cell.glyph == '\0'
                    || (cell.glyph == ' ' && style.exact && style.rendition.attributes == 0);
                (blank
                    && (style.exact
                        || (style.written.has(PenProof::BACKGROUND)
                            && style.written.has(PenProof::INVERSE)))
                    && !style.rendition.inverse)
                    .then_some(style.rendition.background)
            });
            let Some(Some(color)) = colors.next() else {
                continue;
            };
            if !colors.all(|observed| observed == Some(color)) {
                continue;
            }
            let prior = ambient.map_or(color, |(prior, _)| prior);
            if prior != color {
                return;
            }
            let mut protected = ambient.map_or(area, |(_, protected)| protected);
            let protected_right = (protected.column + protected.width).max(column + 1);
            protected.column = protected.column.min(column);
            protected.width = protected_right - protected.column;
            ambient = Some((color, protected));
        }
        backup.ambient = ambient;
    }

    fn checked_area(&self, view: &PredictionView<'_>, area: CellRegion) -> Option<Vec<usize>> {
        let count = usize::from(area.width) * usize::from(area.height);
        if !self.valid || count == 0 || count > MAX_BADGE_CELLS {
            return None;
        }
        let mut offsets = Vec::with_capacity(count);
        for row in area.row..area.row.checked_add(area.height)? {
            for column in area.column..area.column.checked_add(area.width)? {
                let modeled = view.cell(row, column)?;
                let offset = self.offset(row, column);
                let cell = self.cells.get(offset)?;
                let mut glyph = [0; 4];
                let expected = if cell.glyph == '\0' {
                    " "
                } else {
                    cell.glyph.encode_utf8(&mut glyph)
                };
                if modeled.width != 1 || modeled.text != expected {
                    return None;
                }
                offsets.push(offset);
            }
        }
        Some(offsets)
    }

    fn offset(&self, row: u16, column: u16) -> usize {
        usize::from(row) * usize::from(self.columns) + usize::from(column)
    }
}

/// The exact supported character and rendition sequence for a known area.
/// Only use this while no unmodeled app write, scroll or resize intervened.
#[derive(PartialEq, Eq)]
pub(in crate::session) struct Backup {
    pub area: CellRegion,
    bytes: String,
    group_ends: Vec<usize>,
    backgrounds: Vec<Option<Color>>,
    ambient: Option<(Color, CellRegion)>,
    pen: PenProof,
}

impl Backup {
    #[cfg(test)]
    pub fn has_default_background(&self) -> bool {
        self.backgrounds
            .iter()
            .all(|&color| color == Some(Color::Default))
    }

    #[cfg(test)]
    pub fn partial(&self) -> bool {
        self.pen != PenProof::FULL
    }

    pub(super) fn matches_pen(&self, proof: PenProof) -> bool {
        self.pen == proof
    }

    pub(super) fn protected_area(&self) -> CellRegion {
        self.ambient.map_or(self.area, |(_, protected)| protected)
    }

    pub(super) fn ignore_ambient(&mut self) {
        self.ambient = None;
    }

    pub fn has_proven_backgrounds(&self) -> bool {
        self.pen.has(PenProof::INVERSE)
            && (self.ambient.is_some() || self.backgrounds.iter().all(Option::is_some))
    }

    pub fn uniform_background_span(&self, row: u16, column: u16, width: u16) -> bool {
        let offset = usize::from(row) * usize::from(self.area.width) + usize::from(column);
        row < self.area.height
            && column
                .checked_add(width)
                .is_some_and(|end| end <= self.area.width)
            && self
                .backgrounds
                .get(offset..offset + usize::from(width))
                .is_some_and(|span| {
                    span.first().is_some_and(|background| {
                        background.is_some() && span.iter().all(|cell| cell == background)
                    })
                })
    }

    pub fn append_background(&self, out: &mut String, row: u16, column: u16) -> Option<()> {
        if row >= self.area.height || column >= self.area.width {
            return None;
        }
        if let Some((color, _)) = self.ambient {
            if column == 0 {
                color.restore(out, 48, 49);
            }
            return Some(());
        }
        let index = usize::from(row) * usize::from(self.area.width) + usize::from(column);
        let value = (*self.backgrounds.get(index)?)?;
        if column == 0 || self.backgrounds.get(index - 1).copied().flatten() != Some(value) {
            value.restore(out, 48, 49);
        }
        Some(())
    }

    pub fn restore(&self, anchor: Anchor, rendition: Rendition) -> Vec<u8> {
        let mut bytes = String::from("\x1b[?2026h");
        let mut start = 0;
        for &end in &self.group_ends {
            bytes.push_str(&self.bytes[start..end]);
            return_to_anchor(&mut bytes, anchor);
            start = end;
        }
        bytes.push_str(&self.bytes[start..]);
        rendition.restore_components(&mut bytes, self.pen);
        cup(&mut bytes, anchor.row, anchor.column);
        bytes.push_str("\x1b[?2026l");
        bytes.into_bytes()
    }
}

fn cup(out: &mut String, row: u16, column: u16) {
    write!(
        out,
        "\x1b[{};{}H",
        u32::from(row) + 1,
        u32::from(column) + 1
    )
    .expect("String writes succeed");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observation::TerminalObservation;

    #[test]
    fn backdrop_preserves_inverted_literal_colors_and_rejects_inverted_defaults() {
        let mut app = TerminalObservation::new(8, 20);
        app.advance(b"\x1b[2;3H>\x1b[6;2H");
        let area = CellRegion {
            row: 1,
            column: 2,
            width: 1,
            height: 1,
        };
        let view = app.view().unwrap();
        let mut grid = Grid::new(8, 20);
        for (foreground, expected) in [(Color::Ansi(91), Some("\x1b[101m")), (Color::Default, None)]
        {
            let pen = Rendition {
                foreground,
                inverse: true,
                ..Rendition::default()
            };
            grid.print(1, 2, '>', Some((pen, PenProof::FULL)));
            let backup = grid.snapshot(&view, area, PenProof::FULL).unwrap();
            let mut sgr = String::new();
            let restored = backup.append_background(&mut sgr, 0, 0);
            assert_eq!(backup.has_proven_backgrounds(), expected.is_some());
            assert_eq!(restored.map(|_| sgr.as_str()), expected);
        }
    }

    #[test]
    fn snapshot_retains_character_rendition_and_bce() {
        let mut app = TerminalObservation::new(8, 20);
        app.advance(b"\x1b[2;3H\x1b[38;5;1;48;2;2;3;4;1m>\x1b[1X\x1b[0m\x1b[6;2H");
        let mut grid = Grid::new(8, 20);
        let style = Rendition {
            foreground: Color::Indexed(1),
            background: Color::Rgb([2, 3, 4]),
            attributes: 1 << 1,
            ..Rendition::default()
        };
        grid.print(1, 2, '>', Some((style, PenProof::FULL)));
        let area = CellRegion {
            row: 1,
            column: 2,
            width: 2,
            height: 1,
        };
        let view = app.view().unwrap();
        assert!(grid.snapshot(&view, area, PenProof::FULL).is_none());
        grid.erase(1, 3, 4, Some(style.background));
        let backup = grid.snapshot(&view, area, PenProof::FULL).unwrap();
        assert!(!backup.has_default_background());
        assert_eq!(
            backup.restore(Anchor { row: 5, column: 1 }, Rendition::default()),
            concat!(
                "\x1b[?2026h\x1b[2;3H\x1b[0;1;38;5;1;48;2;2;3;4m>",
                "\x1b[2;4H\x1b[0;48;2;2;3;4m\x1b[X",
                "\x1b[0m\x1b[6;2H\x1b[?2026l"
            )
            .as_bytes()
        );
        grid.print(1, 2, '_', Some((style, PenProof::FULL)));
        assert!(grid.snapshot(&view, area, PenProof::FULL).is_none());
    }
}
