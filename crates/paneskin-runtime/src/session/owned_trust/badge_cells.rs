//! Cells that can be restored exactly enough to cover a recognized mark.
//! The strict pane parser calls this only for modeled screen operations.

use std::fmt::Write;

use super::{Anchor, CellRegion, Color, MAX_CELLS, PredictionView, Rendition};

const UNKNOWN: u8 = u8::MAX;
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

pub(super) struct Grid {
    columns: u16,
    cells: Vec<Cell>,
    styles: Vec<Rendition>,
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
            styles: vec![Rendition::default()],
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

    fn style(&mut self, style: Rendition) -> u8 {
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

    pub fn forget(&mut self) {
        if !self.has_known_cells || !self.charge(self.cells.len()) {
            return;
        }
        self.has_known_cells = false;
        self.cells.fill(Cell::UNKNOWN);
        self.styles.truncate(1);
        self.recent_style = 0;
    }

    pub fn print(&mut self, row: u16, column: u16, glyph: char, style: Option<Rendition>) {
        if !self.valid || !self.charge(1) {
            return;
        }
        let style = style.map_or(UNKNOWN, |style| self.style(style));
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
        let style = background.map_or(UNKNOWN, |background| {
            self.style(Rendition {
                background,
                ..Rendition::default()
            })
        });
        self.has_known_cells |= style != UNKNOWN;
        let start = self.offset(row, from);
        let end = self.offset(row, to);
        self.cells[start..end].fill(Cell { glyph: '\0', style });
    }

    pub fn snapshot(&self, view: &PredictionView<'_>, area: CellRegion) -> Option<Backup> {
        let count = usize::from(area.width) * usize::from(area.height);
        if !self.valid || count == 0 || count > MAX_BADGE_CELLS {
            return None;
        }
        let mut bytes = String::new();
        let mut default_background = true;
        for row in area.row..area.row.checked_add(area.height)? {
            for column in area.column..area.column.checked_add(area.width)? {
                let modeled = view.cell(row, column)?;
                if modeled.width != 1 {
                    return None;
                }
                let cell = self.cells.get(self.offset(row, column))?;
                let style = self.styles.get(usize::from(cell.style))?;
                default_background &= style.background == Color::Default && !style.inverse;
                let mut glyph = [0; 4];
                let expected = if cell.glyph == '\0' {
                    " "
                } else {
                    cell.glyph.encode_utf8(&mut glyph)
                };
                if modeled.text != expected {
                    return None;
                }
                cup(&mut bytes, row, column);
                style.restore(&mut bytes);
                if cell.glyph == '\0' {
                    bytes.push_str("\x1b[X");
                } else {
                    bytes.push(cell.glyph);
                }
            }
        }
        Some(Backup {
            area,
            bytes,
            default_background,
        })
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
    default_background: bool,
}

impl Backup {
    pub fn has_default_background(&self) -> bool {
        self.default_background
    }

    pub fn restore(&self, anchor: Anchor, rendition: Rendition) -> Vec<u8> {
        let mut bytes = String::from("\x1b[?2026h");
        bytes.push_str(&self.bytes);
        rendition.restore(&mut bytes);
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
        grid.print(1, 2, '>', Some(style));
        let area = CellRegion {
            row: 1,
            column: 2,
            width: 2,
            height: 1,
        };
        let view = app.view().unwrap();
        assert!(grid.snapshot(&view, area).is_none());
        grid.erase(1, 3, 4, Some(style.background));
        let backup = grid.snapshot(&view, area).unwrap();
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
        grid.print(1, 2, '_', Some(style));
        assert!(grid.snapshot(&view, area).is_none());
    }
}
