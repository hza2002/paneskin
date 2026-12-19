//! Built-in fixture-validated application profiles. Geometry is tentative.
mod claude;
mod codex;

use std::path::Path;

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
    pub decoration: Option<Rect>,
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
/// Parse the version token in the header, leaving its delimiter to the adapter.
fn version_end(view: &PredictionView<'_>, row: u16, start: u16) -> Option<u16> {
    let mut token = String::new();
    let mut end = start;
    while let Some(cell) = view.cell(row, end) {
        let [byte] = cell.text.as_bytes() else { break };
        if cell.width != 1 || !(byte.is_ascii_alphanumeric() || b".-+".contains(byte)) {
            break;
        }
        token.push(char::from(*byte));
        end = end.checked_add(1)?;
    }
    semver::Version::parse(&token).ok().map(|_| end)
}

fn matches(view: &PredictionView<'_>, row: u16, column: u16, text: &str, fold: bool) -> bool {
    text_end(view, row, column, text, fold).is_some()
}

/// A title's first word needs N consecutive non-space, single-column cells.
/// Every such run intersects a multiple of N. Reject sparse rows cheaply,
/// leaving the full header and ambiguity checks to the adapter.
fn may_have_title(view: &PredictionView<'_>, row: u16, title: &str) -> bool {
    let stride = title.chars().take_while(|&ch| ch != ' ').count().max(1);
    (0..view.columns()).step_by(stride).any(|column| {
        view.cell(row, column)
            .is_some_and(|cell| cell.width == 1 && cell.text != " ")
    })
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
fn plain_row(view: &PredictionView<'_>, row: u16) -> bool {
    row < view.rows() && (0..view.columns()).all(|column| view.plain_blank(row, column))
}

/// Between recognized application anchors, admit one unambiguous full-width
/// run of plain cells. Reserve a guard cell on every edge of the rectangle.
fn welcome_band(view: &PredictionView<'_>, top: u16, bottom: u16) -> Result<Rect, &'static str> {
    let width = view
        .columns()
        .checked_sub(2)
        .filter(|&n| n > 0)
        .ok_or("band_geometry")?;
    if top >= bottom || bottom > view.rows() {
        return Err("band_geometry");
    }
    let mut start = top;
    let mut band = None;
    // The exclusive end closes a trailing run without probing outside the view.
    for row in top..=bottom {
        if row < bottom && plain_row(view, row) {
            continue;
        }
        if let Some(height) = (row - start).checked_sub(2).filter(|&n| n > 0) {
            if band.is_some() {
                return Err("band_occupied");
            }
            band = Some(Rect {
                column: 1,
                row: start + 1,
                width,
                height,
            });
        }
        if row < bottom {
            start = row + 1;
        }
    }
    band.ok_or("band_geometry")
}

/// Display spellings of the working directory known to the launcher.
#[derive(Clone)]
pub struct WelcomeDirectory {
    spellings: Vec<String>,
}

impl WelcomeDirectory {
    pub fn new(directory: &Path, home: Option<&Path>) -> Self {
        let mut spellings = Vec::new();
        if directory.is_absolute()
            && let Some(absolute) = directory.to_str()
        {
            spellings.push(absolute.to_owned());
            if let Some(relative) = home
                .and_then(|home| directory.strip_prefix(home).ok())
                .and_then(Path::to_str)
            {
                spellings.push(if relative.is_empty() {
                    "~".to_owned()
                } else {
                    format!("~/{relative}")
                });
            }
        }
        Self { spellings }
    }

    fn matches(&self, view: &PredictionView<'_>, row: u16, start: u16) -> bool {
        self.spellings.iter().any(|path| {
            let mut rest = path.as_str();
            let mut column = start;
            while !rest.is_empty() {
                let Some(cell) = view.cell(row, column) else {
                    return false;
                };
                if cell.width == 0 || cell.text.is_empty() {
                    return false;
                }
                let Some(suffix) = rest.strip_prefix(cell.text) else {
                    return false;
                };
                let Some(next) = column.checked_add(u16::from(cell.width)) else {
                    return false;
                };
                column = next;
                rest = suffix;
            }
            column < view.columns() && blank(view, row, column, false)
        })
    }
}

fn directory_line(
    view: &PredictionView<'_>,
    row: u16,
    start: u16,
    directory: Option<&WelcomeDirectory>,
) -> bool {
    if row >= view.rows() || view.row_wrapped(row) || (row > 0 && view.row_wrapped(row - 1)) {
        return false;
    }
    // A second field after a simple path can look exactly like a space in
    // a filename. Accept the wider spelling only when the whole field agrees.
    simple_directory_line(view, row, start)
        || directory.is_some_and(|directory| directory.matches(view, row, start))
}

fn simple_directory_line(view: &PredictionView<'_>, row: u16, start: u16) -> bool {
    let absolute = matches(view, row, start, "/", false);
    let home = matches(view, row, start, "~", false);
    if !absolute && !home {
        return false;
    }
    let mut end = start + 1;
    if home && !matches(view, row, end, "/", false) {
        return end < view.columns() && blank(view, row, end, false);
    }
    while let Some(cell) = view.cell(row, end) {
        if cell.text == " " {
            return blank(view, row, end, false);
        }
        if cell.width == 0
            || !cell
                .text
                .chars()
                .all(|ch| ch.is_alphanumeric() || "/._-".contains(ch))
        {
            return false;
        }
        let Some(next) = end.checked_add(u16::from(cell.width)) else {
            return false;
        };
        end = next;
    }
    // A field touching the right edge may be clipped or continue on the next row.
    false
}

/// A recognized application target is tentative until the host proves it safe.
pub fn recognize(app: App, view: Option<&PredictionView<'_>>) -> Recognition {
    recognize_with_reason(app, view).0
}

/// The precise rejection tag contains no application text.
pub fn locate_decoration(app: App, view: &PredictionView<'_>) -> Result<Rect, &'static str> {
    let (recognition, reason) = recognize_with_reason(app, Some(view));
    if let Recognition::Tentative(targets) = recognition {
        return targets.decoration.ok_or(reason);
    }
    Err(reason)
}

/// Return one recognition snapshot with a redacted reason for diagnostics.
pub fn recognize_with_reason(
    app: App,
    view: Option<&PredictionView<'_>>,
) -> (Recognition, &'static str) {
    recognize_in_directory(app, view, None)
}

/// Additional directory evidence is optional and never grants drawing authority.
pub fn recognize_in_directory(
    app: App,
    view: Option<&PredictionView<'_>>,
    directory: Option<&WelcomeDirectory>,
) -> (Recognition, &'static str) {
    let Some(view) = view else {
        return (Recognition::Unavailable, "view_absent");
    };
    if !view.syntax_complete() || view.synchronized_update() != SynchronizedUpdate::Disabled {
        return (Recognition::Unavailable, "parser_boundary");
    }
    if !view.alternate() {
        return (Recognition::Absent, "primary_screen");
    }
    match app {
        App::Claude => claude::inspect(view, directory),
        App::Codex => codex::inspect(view, directory),
    }
}
