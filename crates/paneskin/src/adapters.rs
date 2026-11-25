//! Built-in fixture-validated application profiles. Geometry is tentative.
use paneskin_runtime::{
    framing::SynchronizedUpdate,
    observation::{PredictionStatus, PredictionView},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    Claude,
    Codex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub column: u16,
    pub row: u16,
    pub width: u16,
    pub height: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Targets {
    pub title: Rect,
    pub logo: Rect,
    pub observation: PredictionStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recognition {
    Unavailable,
    Absent,
    Ambiguous,
    Tentative(Targets),
}

fn text_end(
    view: &PredictionView<'_>,
    row: u16,
    column: u16,
    text: &str,
    fold: bool,
) -> Option<u16> {
    let mut column = column;
    for ch in text.chars() {
        let cell = view.cell(row, column)?;
        let mut encoded = [0; 4];
        let expected = ch.encode_utf8(&mut encoded);
        if cell.width != 1
            || !(if fold {
                cell.text.eq_ignore_ascii_case(expected)
            } else {
                cell.text == expected
            })
        {
            return None;
        }
        column = column.checked_add(1)?;
    }
    Some(column)
}
fn matches(view: &PredictionView<'_>, row: u16, column: u16, text: &str, fold: bool) -> bool {
    text_end(view, row, column, text, fold).is_some()
}
fn find(view: &PredictionView<'_>, row: u16, text: &str) -> Option<u16> {
    (0..view.columns()).find(|&col| matches(view, row, col, text, true))
}
fn blank(view: &PredictionView<'_>, row: u16, start: u16, nbsp: bool) -> bool {
    (start..view.columns()).all(|col| {
        view.cell(row, col)
            .is_some_and(|c| c.width == 1 && (c.text == " " || (nbsp && c.text == "\u{a0}")))
    })
}
fn first(view: &PredictionView<'_>, row: u16) -> Option<u16> {
    (0..view.columns()).find(|&col| {
        view.cell(row, col)
            .is_some_and(|c| c.width != 1 || c.text != " ")
    })
}
fn has(view: &PredictionView<'_>, text: &str) -> bool {
    (0..view.rows()).any(|row| find(view, row, text).is_some())
}
fn separator(view: &PredictionView<'_>, row: u16) -> bool {
    let mut count = 0;
    for col in 0..view.columns() {
        let Some(cell) = view.cell(row, col) else {
            return false;
        };
        if cell.width != 1 || !matches!(cell.text, " " | "─") {
            return false;
        }
        count += usize::from(cell.text == "─");
    }
    count > 0
}
/// Recognize a version-specific prediction. A match grants neither cell trust
/// nor permission to modify original output or place graphics.
pub fn recognize(app: App, view: Option<&PredictionView<'_>>) -> Recognition {
    let Some(view) = view else {
        return Recognition::Unavailable;
    };
    if !view.syntax_complete() || view.synchronized_update() != SynchronizedUpdate::Disabled {
        return Recognition::Unavailable;
    }
    if !view.alternate() {
        return Recognition::Absent;
    }
    if has(view, "Accessing workspace:") || has(view, "Yes, I trust this folder") {
        return Recognition::Absent;
    }
    let menu = has(view, "transcript")
        && has(view, "close")
        && (0..view.rows()).any(|row| {
            find(view, row, "shortcuts").is_some() && find(view, row, "for shortcuts").is_none()
        });
    if menu {
        return Recognition::Absent;
    }
    let mut header = None;
    for row in 0..view.rows() {
        let candidate = match app {
            App::Codex => first(view, row).and_then(|col| {
                text_end(view, row, col, ">_ OpenAI Codex (v0.167.1)", false)
                    .is_some_and(|end| blank(view, row, end, false))
                    .then_some([col + 3, row, 12, 1])
            }),
            App::Claude => text_end(view, row, 0, " ▐▛███▛█   Claude Code v2.1.311", false)
                .is_some_and(|end| blank(view, row, end, false))
                .then_some([11, row, 11, 1]),
        };
        if let Some(rect) = candidate {
            if header.is_some() {
                return Recognition::Ambiguous;
            }
            header = Some(rect);
        }
    }
    let Some(rect) = header else {
        return Recognition::Absent;
    };
    let row = rect[1];
    if row >= 8 {
        return Recognition::Absent;
    }
    let context = match app {
        App::Codex => {
            let directory = (row + 1..(row + 5).min(view.rows())).any(|r| {
                first(view, r).is_some_and(|col| {
                    matches(view, r, col, "/", false)
                        && (col + 1..view.columns()).any(|c| matches(view, r, c, "/", false))
                })
            });
            let prompt = (view.rows().saturating_sub(6)..view.rows()).any(|r| {
                first(view, r)
                    .is_some_and(|col| matches(view, r, col, "› Ask Codex to do anything", false))
            });
            directory && prompt && find(view, view.rows() - 1, "? for shortcuts").is_some()
        }
        App::Claude => {
            let logo = row + 2 < view.rows()
                && matches(view, row + 1, 0, "▝▜██████▀", false)
                && matches(view, row + 2, 0, " ▝▝   ▝▝ ", false)
                && matches(view, row + 2, 11, "/", false);
            let prompt = (view.rows().saturating_sub(6)..view.rows()).any(|r| {
                r > 0
                    && r + 1 < view.rows()
                    && matches(view, r, 0, "❯", false)
                    && blank(view, r, 1, true)
                    && separator(view, r - 1)
                    && separator(view, r + 1)
            });
            logo && prompt && find(view, view.rows() - 1, "shift+tab to cycle").is_some()
        }
    };
    if !context {
        return Recognition::Absent;
    }
    let title = Rect {
        column: rect[0],
        row,
        width: rect[2],
        height: 1,
    };
    let logo = match app {
        App::Claude => Rect {
            column: 0,
            row,
            width: 9,
            height: 3,
        },
        App::Codex => Rect {
            column: title.column - 3,
            row,
            width: 2,
            height: 1,
        },
    };
    Recognition::Tentative(Targets {
        title,
        logo,
        observation: view.status(),
    })
}
