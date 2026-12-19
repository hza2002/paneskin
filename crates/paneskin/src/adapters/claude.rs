use super::*;

const TITLE: &str = "Claude Code";
const VERSION_PREFIX: &str = " v";

pub(super) fn inspect(
    view: &PredictionView<'_>,
    directory: Option<&WelcomeDirectory>,
) -> (Recognition, &'static str) {
    let mut title = None;
    for row in 0..view.rows() {
        if !may_have_title(view, row, TITLE) {
            continue;
        }
        let Some(column) = find(view, row, TITLE) else {
            continue;
        };
        let Some(end) = text_end(view, row, column, TITLE, false) else {
            continue;
        };
        if !text_end(view, row, end, VERSION_PREFIX, false)
            .and_then(|start| version_end(view, row, start))
            .is_some_and(|end| blank(view, row, end, false))
        {
            continue;
        }
        if title.is_some() {
            return (Recognition::Ambiguous, "multiple_headers");
        }
        title = Some(Rect {
            column,
            row,
            width: end - column,
            height: 1,
        });
    }
    let Some(title) = title else {
        return (Recognition::Absent, "header_absent");
    };
    let Some(logo) = welcome_logo(view, title) else {
        return (Recognition::Absent, "welcome_context");
    };
    if !directory_line(view, title.row + 2, title.column, directory) {
        return (Recognition::Absent, "welcome_directory_unconfirmed");
    }
    let decoration = composer(view, title.row + logo.height)
        .ok_or("claude_welcome")
        .and_then(|composer| welcome_band(view, logo.row + logo.height, composer));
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

fn welcome_logo(view: &PredictionView<'_>, title: Rect) -> Option<Rect> {
    // The welcome header pairs the application's mark with title, model and
    // directory fields on successive rows. All earlier rows must be blank.
    let directory = title.row.checked_add(2)?;
    if !(0..title.row).all(|row| plain_row(view, row))
        || !view
            .cell(title.row + 1, title.column)
            .is_some_and(|cell| cell.width != 0 && cell.text != " ")
    {
        return None;
    }

    let mut left = title.column;
    let mut right = 0;
    for row in title.row..=directory {
        for column in 0..title.column {
            let cell = view.cell(row, column)?;
            if cell.width != 1 {
                return None;
            }
            if cell.text != " " {
                let mut glyphs = cell.text.chars();
                if !matches!(glyphs.next(), Some('\u{2580}'..='\u{259f}'))
                    || glyphs.next().is_some()
                {
                    return None;
                }
                left = left.min(column);
                right = right.max(column + 1);
            }
        }
    }
    // The lower body and feet distinguish a mark from a bare title even as
    // the upper cells animate. Require the gap before adjacent header text.
    if right == 0
        || right >= title.column
        || (title.row + 1..=directory)
            .any(|row| (left..right).all(|col| matches(view, row, col, " ", false)))
    {
        return None;
    }
    Some(Rect {
        column: left,
        row: title.row,
        width: right - left,
        height: directory - title.row + 1,
    })
}

fn composer(view: &PredictionView<'_>, start: u16) -> Option<u16> {
    let mut dividers = (start..view.rows()).filter(|&row| horizontal_divider(view, row));
    let mut upper = dividers.next()?;
    let mut matched = None;
    for lower in dividers {
        if upper + 1 < lower
            && first(view, upper + 1).is_some_and(|col| matches(view, upper + 1, col, "❯", false))
        {
            if matched.is_some() {
                return None;
            }
            matched = Some(upper);
        }
        upper = lower;
    }
    matched
}

fn horizontal_divider(view: &PredictionView<'_>, row: u16) -> bool {
    matches(view, row, 0, "─", false)
        && (1..view.columns()).all(|column| matches(view, row, column, "─", false))
}
