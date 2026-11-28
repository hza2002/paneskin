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
fn exact_line(view: &PredictionView<'_>, row: u16, text: &str) -> bool {
    text_end(view, row, 0, text, false).is_some_and(|end| blank(view, row, end, false))
}

fn plain_row(view: &PredictionView<'_>, row: u16) -> bool {
    row < view.rows() && (0..view.columns()).all(|column| view.plain_blank(row, column))
}

fn directory_line(view: &PredictionView<'_>, row: u16, start: u16, allow_home: bool) -> bool {
    // Both applications can abbreviate the home directory as ~/; both forms are
    // single-line paths without adjacent status text.
    let home_relative = allow_home && matches(view, row, start, "~/", false);
    let min_slashes = if home_relative { 1 } else { 2 };
    let prefix = start + u16::from(home_relative);
    let mut end = prefix;
    let mut slashes = 0;
    while let Some(cell) = view.cell(row, end) {
        if cell.text == " " {
            break;
        }
        if cell.width != 1
            || !cell.text.as_bytes().iter().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-')
            })
        {
            return false;
        }
        slashes += usize::from(cell.text == "/");
        end += 1;
    }
    matches(view, row, prefix, "/", false)
        && slashes >= min_slashes
        && end < view.columns()
        && blank(view, row, end, false)
}

fn full_divider(view: &PredictionView<'_>, row: u16) -> bool {
    (0..view.columns()).all(|column| matches(view, row, column, "─", false))
}

fn codex_guide_visible(view: &PredictionView<'_>) -> bool {
    exact_line(
        view,
        4,
        "  To get started, describe a task or try one of these commands:",
    )
}

/// Codex 0.172.0 adds its command guide after the first welcome render.
fn codex_guide_band(view: &PredictionView<'_>) -> Result<(u16, u16), &'static str> {
    let prompt = view
        .rows()
        .checked_sub(4)
        .filter(|&row| row >= 15)
        .ok_or("guide_geometry")?;
    for (row, line) in [
        (
            6,
            "  /init - create an AGENTS.md file with instructions for Codex",
        ),
        (7, "  /status - show current session configuration"),
        (8, "  /permissions - choose what Codex is allowed to do"),
        (
            9,
            "  /model - choose what model and reasoning effort to use",
        ),
        (10, "  /review - review any changes and find issues"),
    ] {
        if !exact_line(view, row, line) {
            return Err("guide_commands");
        }
    }
    if ![3, 5, 11].into_iter().all(|row| plain_row(view, row)) {
        return Err("guide_separator");
    }
    // Codex can add a quota notice in the transcript and a matching badge
    // immediately above the prompt. Keep both outside the decoration.
    let top = if quota_notice(view, 12)? { 13 } else { 11 };
    let bottom = if top == 13 { prompt - 2 } else { prompt - 1 };
    Ok((top, bottom))
}

fn quota_notice(view: &PredictionView<'_>, row: u16) -> Result<bool, &'static str> {
    if let Some(mut end) = text_end(view, row, 0, "⚠ Heads up, you have less than ", false) {
        let digits_start = end;
        while end - digits_start < 3
            && view.cell(row, end).is_some_and(|c| {
                c.width == 1 && c.text.len() == 1 && c.text.as_bytes()[0].is_ascii_digit()
            })
        {
            end += 1;
        }
        if end == digits_start
            || !text_end(
                view,
                row,
                end,
                "% of your weekly limit left. Run /status for a breakdown.",
                false,
            )
            .is_some_and(|end| blank(view, row, end, false))
        {
            return Err("guide_quota_text");
        }
        Ok(true)
    } else {
        Ok(false)
    }
}

const CLAUDE_326_TITLE: &str = "Claude Code v2.1.326";

fn claude_326_header(view: &PredictionView<'_>, row: u16) -> bool {
    let title = text_end(view, row, 11, CLAUDE_326_TITLE, false)
        .is_some_and(|end| blank(view, row, end, false));
    title
        && matches(view, row, 9, "  ", false)
        // Claude animates the logo while the title stays fixed.
        && (0..9).all(|column| {
            view.cell(row, column).is_some_and(|cell| {
                cell.width == 1
                    && (cell.text == " "
                        || (cell.text.len() == 3
                            && matches!(cell.text.chars().next(), Some('\u{2580}'..='\u{259f}'))))
            })
        })
}

fn claude_326_band(view: &PredictionView<'_>, prompt: u16) -> Result<(u16, u16), &'static str> {
    let divider = prompt.checked_sub(1).ok_or("band_geometry")?;
    if !matches(view, prompt, 0, "❯", false)
        || !full_divider(view, divider)
        || !full_divider(view, prompt + 1)
    {
        return Err("claude_welcome");
    }
    let safe_mode = exact_line(
        view,
        5,
        "⚠ Safe mode: all customizations are off (CLAUDE.md, skills, plugins, hooks, MCP, agents, and more)",
    ) && exact_line(
        view,
        6,
        "  Restart without --safe-mode to turn them back on",
    );
    let mut top = if safe_mode { 7 } else { 4 };
    // A first-run notification can wrap differently at each window width.
    // Only the known notification introduces a group of prefixed lines.
    let notice = top + 1;
    if exact_line(
        view,
        notice,
        "▎ Auto mode is now Claude Code's default permission mode.",
    ) {
        top = notice + 1;
        while top < divider && matches(view, top, 0, "▎ ", false) {
            top += 1;
        }
    }
    // The effort badge and login status are above the composer divider.
    let bottom = divider.checked_sub(1).ok_or("band_geometry")?;
    Ok((top, bottom))
}

/// The only candidate is the profile's semantic welcome band, which becomes
/// the transcript as soon as output arrives. Guard rows and edge cells are
/// checked with the band and then excluded from the returned rectangle.
fn welcome_decoration(
    app: App,
    view: &PredictionView<'_>,
    title: Rect,
    prompt_from_bottom: u16,
) -> Result<Rect, &'static str> {
    if title.row != 1 || !plain_row(view, 0) {
        return Err("welcome_header");
    }
    let prompt = view
        .rows()
        .checked_sub(prompt_from_bottom)
        .ok_or("band_geometry")?;
    let (top, bottom) = match app {
        App::Claude if claude_326_header(view, title.row) => {
            // A configured status line adds one footer row. Validate both dividers.
            let prompt = if matches(view, prompt, 0, "❯", false) {
                prompt
            } else {
                prompt.checked_sub(1).ok_or("band_geometry")?
            };
            claude_326_band(view, prompt)?
        }
        App::Claude => {
            const WARNING: &str = concat!(
                "⚠ Safe mode: all customizations are disabled ",
                "(CLAUDE.md, skills, plugins, hooks, MCP, agents, and more)"
            );
            if view.cursor() != (prompt, 2)
                || !directory_line(view, 3, 11, false)
                || !plain_row(view, 4)
                || !matches(view, prompt, 0, "❯", false)
                || !blank(view, prompt, 1, true)
                || !full_divider(view, prompt.checked_sub(1).ok_or("band_geometry")?)
                || !full_divider(view, prompt + 1)
                || !exact_line(
                    view,
                    prompt + 2,
                    "  -- INSERT -- ⏵⏵ auto mode on (shift+tab to cycle)",
                )
            {
                return Err("claude_welcome");
            }
            let top = if exact_line(view, 5, WARNING)
                && exact_line(view, 6, "  Restart without --safe-mode to re-enable")
            {
                7
            } else {
                4
            };
            (top, prompt - 1)
        }
        App::Codex => {
            if title.column != 5
                || !matches(view, 2, 0, "     ", false)
                || !directory_line(view, 2, 5, true)
            {
                return Err("codex_directory");
            }
            if prompt_from_bottom == 3 {
                if codex_guide_visible(view) {
                    codex_guide_band(view)?
                } else if quota_notice(view, 4)? && plain_row(view, 3) {
                    (5, prompt.checked_sub(3).ok_or("band_geometry")?)
                } else {
                    (3, prompt - 1)
                }
            } else {
                if view.cursor() != (prompt, 2)
                    || !blank(
                        view,
                        prompt.checked_sub(1).ok_or("band_geometry")?,
                        0,
                        false,
                    )
                    || !exact_line(view, prompt, "› Ask Codex to do anything")
                    || !(prompt + 1..view.rows() - 1).all(|row| blank(view, row, 0, false))
                    || !exact_line(view, view.rows() - 1, "  ? for shortcuts")
                {
                    return Err("codex_initial_prompt");
                }
                // The prompt is padded by styled spaces in the recording. Keep
                // its upper padding outside the welcome band as well.
                (3, prompt - 1)
            }
        }
    };
    let height = bottom
        .checked_sub(top)
        .ok_or("band_geometry")?
        .checked_sub(2)
        .ok_or("band_geometry")?;
    let width = view.columns().checked_sub(2).ok_or("band_geometry")?;
    if height == 0 || width == 0 || !(top..bottom).all(|row| plain_row(view, row)) {
        return Err("band_occupied");
    }

    Ok(Rect {
        column: 1,
        row: top + 1,
        width,
        height,
    })
}

/// Recognize a version-specific prediction. A match grants neither cell trust
/// nor permission to modify original output or place graphics.
pub fn recognize(app: App, view: Option<&PredictionView<'_>>) -> Recognition {
    inspect(app, view).0
}

/// The precise rejection tag contains no application text.
pub fn locate_decoration(app: App, view: &PredictionView<'_>) -> Result<Rect, &'static str> {
    let (recognition, reason) = inspect(app, Some(view));
    if let Recognition::Tentative(targets) = recognition {
        return targets.decoration.ok_or(reason);
    }
    Err(reason)
}

fn inspect(app: App, view: Option<&PredictionView<'_>>) -> (Recognition, &'static str) {
    let Some(view) = view else {
        return (Recognition::Unavailable, "view_absent");
    };
    if !view.syntax_complete() || view.synchronized_update() != SynchronizedUpdate::Disabled {
        return (Recognition::Unavailable, "parser_boundary");
    }
    if !view.alternate() {
        return (Recognition::Absent, "primary_screen");
    }
    if has(view, "Accessing workspace:") || has(view, "Yes, I trust this folder") {
        return (Recognition::Absent, "workspace_trust");
    }
    let menu = has(view, "transcript")
        && has(view, "close")
        && (0..view.rows()).any(|row| {
            find(view, row, "shortcuts").is_some() && find(view, row, "for shortcuts").is_none()
        });
    if menu {
        return (Recognition::Absent, "menu");
    }
    let mut header = None;
    for row in 0..view.rows() {
        let candidate = match app {
            App::Codex => first(view, row).and_then(|col| {
                let (prompt_from_bottom, _) = [
                    (4, ">_ OpenAI Codex (v0.167.1)"),
                    (3, ">_ OpenAI Codex (v0.172.0)"),
                ]
                .into_iter()
                .find(|&(_, signature)| {
                    text_end(view, row, col, signature, false)
                        .is_some_and(|end| blank(view, row, end, false))
                })?;
                Some(([col + 3, row, 12, 1], prompt_from_bottom))
            }),
            App::Claude if claude_326_header(view, row) => Some(([11, row, 11, 1], 3)),
            App::Claude => text_end(view, row, 0, " ▐▛███▛█   Claude Code v2.1.311", false)
                .is_some_and(|end| blank(view, row, end, false))
                .then_some(([11, row, 11, 1], 3)),
        };
        if let Some(rect) = candidate {
            if header.is_some() {
                return (Recognition::Ambiguous, "multiple_headers");
            }
            header = Some(rect);
        }
    }
    let Some((rect, prompt_from_bottom)) = header else {
        return (Recognition::Absent, "header_absent");
    };
    let row = rect[1];
    if row >= 8 {
        return (Recognition::Absent, "header_position");
    }
    let context = match app {
        App::Codex if prompt_from_bottom == 3 => row == 1 && directory_line(view, 2, 5, true),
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
        App::Claude if claude_326_header(view, row) => {
            row == 1 && directory_line(view, 3, 11, true)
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
        return (Recognition::Absent, "welcome_context");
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
    let decoration = welcome_decoration(app, view, title, prompt_from_bottom);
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
