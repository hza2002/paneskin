//! Codex welcome structure observed in the alternate screen.
use super::{
    PredictionView, Recognition, Rect, Targets, blank, blank_band, directory_line, find, first,
    matches, plain_row, text_end, version_end,
};

const MARK: &str = ">_";
const NAME: &str = "OpenAI Codex";

pub(super) fn inspect(view: &PredictionView<'_>) -> (Recognition, &'static str) {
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
    let Some(directory) = title.row.checked_add(1).filter(|&row| {
        first(view, row) == Some(title.column) && directory_line(view, row, title.column, true)
    }) else {
        return (Recognition::Absent, "welcome_context");
    };
    let Some(prompt) = composer(view, directory) else {
        return (Recognition::Absent, "welcome_context");
    };
    let decoration = decoration(view, directory, prompt);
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
    (cursor_row + 1..view.rows()).find(|&row| find(view, row, "for shortcuts").is_some())?;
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

fn decoration(
    view: &PredictionView<'_>,
    directory: u16,
    prompt: u16,
) -> Result<Rect, &'static str> {
    let first_row = directory + 1;
    let mut top = first_row;
    let mut bottom = prompt.checked_sub(1).ok_or("band_geometry")?;
    let footer_badge = bottom
        .checked_sub(1)
        .filter(|&row| row >= top && quota_badge(view, row));
    if let Some(row) = footer_badge {
        bottom = row;
    }
    if let Some(row) = (first_row..bottom).find(|&row| !plain_row(view, row)) {
        if let Some(after_guide) = guide_end(view, row, bottom) {
            top = after_guide;
        }
        let before_notices = top;
        while let Some(next) = (top..bottom).find(|&row| !plain_row(view, row))
            && let Some(end) = notice_end(view, next, bottom)
        {
            top = end;
        }
        // The badge can disappear independently of its transcript notices.
        if top != before_notices && footer_badge.is_none() {
            bottom = bottom.checked_sub(1).ok_or("band_geometry")?;
        }
    }
    blank_band(view, top, bottom)
}

fn guide_end(view: &PredictionView<'_>, intro: u16, before: u16) -> Option<u16> {
    // An indented intro followed by the rendered help list is welcome chrome.
    // Accept command additions, reordering, and changed descriptions.
    let indent = first(view, intro).filter(|&column| column > 0)?;
    find(view, intro, "commands")?;
    let mut end = intro + 1;
    while end < before && (view.row_wrapped(end - 1) || plain_row(view, end)) {
        end += 1;
    }
    let mut init = false;
    let mut status = false;
    while end < before {
        let row = end;
        if first(view, row) != Some(indent)
            || !matches(view, row, indent, "/", false)
            || find(view, row, " - ").is_none()
        {
            break;
        }
        init |= matches(view, row, indent, "/init ", false);
        status |= matches(view, row, indent, "/status ", false);
        end = row + 1;
        while end < before && view.row_wrapped(end - 1) {
            end += 1;
        }
    }
    (init && status).then_some(end)
}

fn quota_badge(view: &PredictionView<'_>, row: u16) -> bool {
    first(view, row).is_some_and(|column| matches(view, row, column, "⚠", false))
        && (find(view, row, "weekly limit").is_some()
            || find(view, row, "5h limit: only ").is_some())
        && find(view, row, "/status").is_some()
}

/// Codex may explicitly wrap its warning using an indented continuation.
/// Accept the complete warning grammar before excluding any continuation.
fn notice_end(view: &PredictionView<'_>, row: u16, before: u16) -> Option<u16> {
    let start = first(view, row)?;
    if !matches(view, row, start, "⚠", false) {
        return None;
    }
    let mut text = String::new();
    for line in row..before {
        let column = first(view, line)?;
        if line != row && !view.row_wrapped(line - 1) && column != start + 2 {
            break;
        }
        if line != row {
            text.push(' ');
        }
        for col in column..view.columns() {
            text.push_str(view.cell(line, col)?.text);
        }
        text.truncate(text.trim_end().len());
        let Some(rest) = text.strip_prefix("⚠ Heads up, you have less than ") else {
            if line == row && "⚠ Heads up, you have less than ".starts_with(&text) {
                continue;
            }
            break;
        };
        if let Some((percent, suffix)) = rest.split_once("% of your ")
            && percent.parse::<u8>().is_ok_and(|n| n <= 100)
            && suffix
                .strip_suffix(" limit left. Run /status for a breakdown.")
                .is_some_and(|period| {
                    !period.is_empty() && period.bytes().all(|b| b.is_ascii_alphanumeric())
                })
        {
            return Some(line + 1);
        }
        // The warning is a single bounded app message.
        if text.len() > 160 {
            break;
        }
    }
    None
}
