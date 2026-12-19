//! Codex welcome structure observed in the alternate screen.
use super::{
    PredictionView, Recognition, Rect, Targets, WelcomeDirectory, blank, directory_line, first,
    matches, may_have_title, plain_row, text_end, version_end, welcome_band,
};

const MARK: &str = ">_";
const NAME: &str = "OpenAI Codex";

pub(super) fn inspect(
    view: &PredictionView<'_>,
    directory: Option<&WelcomeDirectory>,
) -> (Recognition, &'static str) {
    let mut headers = (0..view.rows()).filter_map(|row| header(view, row));
    let Some((title, logo)) = headers.next() else {
        return (Recognition::Absent, "header_absent");
    };
    if headers.next().is_some() {
        return (Recognition::Ambiguous, "multiple_headers");
    }
    // A title appearing under existing output may be transcript text.
    if !(0..title.row).all(|row| plain_row(view, row)) {
        return (Recognition::Absent, "welcome_header");
    }
    let Some(directory_row) = title.row.checked_add(1).filter(|&row| {
        first(view, row) == Some(title.column) && directory_line(view, row, title.column, directory)
    }) else {
        return (Recognition::Absent, "welcome_directory_unconfirmed");
    };
    // A reply may move the cursor away from the composer while the native
    // header remains visible. Only the center needs a lower boundary.
    let decoration = composer(view, directory_row)
        .ok_or("welcome_context")
        .and_then(|prompt| welcome_band(view, directory_row + 1, prompt - 1));
    (
        Recognition::Tentative(Targets {
            title,
            logo,
            decoration: decoration.ok(),
            observation: view.status(),
        }),
        decoration.err().unwrap_or("recognized"),
    )
}

fn header(view: &PredictionView<'_>, row: u16) -> Option<(Rect, Rect)> {
    if !may_have_title(view, row, NAME) {
        return None;
    }
    let column = first(view, row)?;
    let after_mark = text_end(view, row, column, MARK, false)?;
    let title_column = text_end(view, row, after_mark, " ", false)?;
    let after_title = text_end(view, row, title_column, NAME, false)?;
    let version = text_end(view, row, after_title, " (v", false)?;
    let after_version = version_end(view, row, version)?;
    let end = text_end(view, row, after_version, ")", false)?;
    blank(view, row, end, false).then_some((
        Rect {
            column: title_column,
            row,
            width: after_title - title_column,
            height: 1,
        },
        Rect {
            column,
            row,
            width: after_mark - column,
            height: 1,
        },
    ))
}

fn composer(view: &PredictionView<'_>, directory: u16) -> Option<u16> {
    let (cursor_row, cursor_column) = view.cursor();
    // A Codex particle can replace the marker while the composer is empty.
    // Use the cursor on that row, so Braille in the transcript is not a prompt.
    let marker = |row| {
        matches(view, row, 0, "›", false)
            || (row == cursor_row
                && view.cell(row, 0).is_some_and(|cell| {
                    cell.width == 1
                        && cell
                            .text
                            .chars()
                            .next()
                            .is_some_and(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch))
                }))
    };
    if cursor_column < 2 || cursor_row <= directory {
        return None;
    }
    if marker(cursor_row) {
        return Some(cursor_row);
    }
    // The cursor can briefly sit on the blank padding above the composer.
    let next = cursor_row.checked_add(1)?;
    if plain_row(view, cursor_row) && marker(next) {
        return Some(next);
    }
    // With a multiline draft the cursor can sit below the prompt marker.
    // Only cross rendered draft rows, and require the composer to be followed
    // by the Codex footer rather than by more transcript content.
    let footer = (cursor_row + 1..view.rows()).find(|&row| first(view, row).is_some())?;
    if footer == cursor_row + 1 || first(view, footer)? < 2 {
        return None;
    }
    for row in (directory + 1..cursor_row).rev() {
        if marker(row) {
            return Some(row);
        }
        if !first(view, row).is_some_and(|column| column >= 2) {
            break;
        }
    }
    None
}
