#![cfg(feature = "graphics-lab")]

use base64::{Engine, engine::general_purpose::STANDARD};
use paneskin::adapters::{
    App, Recognition, Rect, Targets, WelcomeDirectory, locate_decoration, recognize,
    recognize_in_directory,
};
use paneskin_runtime::observation::{TerminalObservation, Uncertainty};
use serde_json::Value;
use std::{path::Path, time::Duration};

const CLAUDE: &str = include_str!(
    "../../../docs/evidence/cli-observation-fixtures/claude/main-resize-exit.events.json"
);
const CURRENT_CLAUDE: &str = include_str!(
    "../../../docs/evidence/owned-preview-2026-11-25/claude-2.1.326-startup.events.json"
);
const CODEX: &str = include_str!(
    "../../../docs/evidence/cli-observation-fixtures/codex/main-menu-resize-exit.events.json"
);
const CURRENT_CODEX: &str = include_str!(
    "../../../docs/evidence/owned-preview-2026-11-25/codex-0.172.0-startup.events.json"
);
const TRUST: &str =
    include_str!("../../../docs/evidence/cli-observation-fixtures/claude/trust-resize.events.json");
const MENU: &str = include_str!(
    "../../../docs/evidence/cli-observation-fixtures/codex/menu-resize-exit.events.json"
);
const STARTUP: &str = include_str!(
    "../../../docs/evidence/cli-observation-fixtures/codex/startup-resize.events.json"
);
const TRANSCRIPT: &str =
    include_str!("../../../docs/evidence/cli-observation-fixtures/codex/brand-reply.events.json");

fn advance(model: &mut TerminalObservation, bytes: &[u8]) {
    model.advance_with_clock(bytes, || Duration::ZERO);
}

fn replay(recording: &str, events: usize, mut bytes: usize) -> TerminalObservation {
    let events_json: Vec<Value> = serde_json::from_str(recording).unwrap();
    assert!(events == usize::MAX || events <= events_json.len());
    let finite_byte_cut = bytes != usize::MAX;
    let mut model = None::<TerminalObservation>;
    for event in events_json.iter().take(events) {
        if bytes == 0 {
            break;
        }
        match event["kind"].as_str().unwrap() {
            "resize" => {
                let rows = event["rows"].as_u64().unwrap() as u16;
                let columns = event["columns"].as_u64().unwrap() as u16;
                if let Some(model) = &mut model {
                    model.resize(rows, columns);
                } else {
                    model = Some(TerminalObservation::new(rows, columns));
                }
            }
            "output" => {
                let data = STANDARD.decode(event["base64"].as_str().unwrap()).unwrap();
                let take = data.len().min(bytes);
                for chunk in data[..take].chunks(128) {
                    advance(model.as_mut().unwrap(), chunk);
                }
                bytes -= take;
            }
            "stop" | "scripted_action" | "synthetic_terminal_reply" => {}
            kind => panic!("unknown recording event: {kind}"),
        }
    }
    if finite_byte_cut {
        assert_eq!(bytes, 0, "recording did not reach the requested byte cut");
    }
    let model = model.unwrap();
    assert!(
        model.view().is_some(),
        "recording exceeds prediction budget: {:?}, event cut={events}",
        model.status()
    );
    model
}

fn classify(app: App, model: &TerminalObservation) -> Recognition {
    recognize(app, model.view().as_ref())
}

fn rect(column: u16, row: u16, width: u16, height: u16) -> Rect {
    Rect {
        column,
        row,
        width,
        height,
    }
}

#[test]
fn real_first_recognition_matches_recorded_geometry() {
    for (app, recording, bytes, title, logo) in [
        (
            App::Claude,
            CLAUDE,
            5561,
            rect(11, 1, 11, 1),
            rect(0, 1, 9, 3),
        ),
        (App::Codex, CODEX, 2419, rect(5, 1, 12, 1), rect(2, 1, 2, 1)),
    ] {
        let model = replay(recording, usize::MAX, bytes);
        assert_eq!(
            classify(app, &model),
            Recognition::Tentative(Targets {
                title,
                logo,
                decoration: match app {
                    // The resized Claude replay has an effort row immediately
                    // above the composer and an empty, separately guarded body.
                    App::Claude => Some(rect(1, 8, 116, 14)),
                    App::Codex => Some(rect(1, 4, 236, 48)),
                },
                observation: model.status()
            })
        );
    }
}

#[test]
fn protected_context_and_original_recording_boundaries() {
    for (app, recording, events) in [
        (App::Claude, TRUST, 13),
        (App::Codex, CODEX, 127),
        (App::Codex, TRANSCRIPT, 208),
        (App::Codex, MENU, 100),
        (App::Codex, STARTUP, 1),
    ] {
        let model = replay(recording, events, usize::MAX);
        let state = classify(app, &model);
        assert!(
            !matches!(state, Recognition::Tentative(_)),
            "{app:?} events={events}: {state:?}"
        );
    }
    let startup = replay(STARTUP, 77, usize::MAX);
    let Recognition::Tentative(targets) = classify(App::Codex, &startup) else {
        panic!("expected a candidate after startup resize");
    };
    assert!(
        targets
            .observation
            .uncertainty
            .contains(Uncertainty::RESIZED)
    );
    assert_eq!(targets.observation, startup.status());
    // Geometry follows the rendered guide, while the observation still
    // carries resize uncertainty for the independent terminal proof.
    assert_eq!(targets.decoration, Some(rect(1, 12, 98, 12)));
}

#[test]
fn claude_logo_padding_cannot_include_unrecognized_content() {
    let mut model = replay(CLAUDE, usize::MAX, 5561);
    advance(&mut model, b"\x1b[4;9HX");
    assert_eq!(classify(App::Claude, &model), Recognition::Absent);
}

#[test]
fn duplicate_headers_and_wide_or_combining_cells_never_match() {
    let mut model = replay(CODEX, usize::MAX, 2419);
    advance(&mut model, b"\x1b[7;3H>_ OpenAI Codex (v0.167.1)\x1b[K");
    assert_eq!(classify(App::Codex, &model), Recognition::Ambiguous);

    for edit in ["\x1b[2;6H中", "\x1b[2;6HO\u{301}"] {
        let mut model = replay(CODEX, usize::MAX, 2419);
        advance(&mut model, edit.as_bytes());
        assert_eq!(classify(App::Codex, &model), Recognition::Absent);
    }
}

#[test]
fn unavailable_prediction_and_partial_controls_cannot_match() {
    assert_eq!(recognize(App::Codex, None), Recognition::Unavailable);
    let mut model = replay(CODEX, usize::MAX, 2419);
    advance(&mut model, b"\x1b[?2026h");
    assert_eq!(classify(App::Codex, &model), Recognition::Unavailable);
    advance(&mut model, b"\x1b[?2026l");
    assert!(matches!(
        classify(App::Codex, &model),
        Recognition::Tentative(_)
    ));
    advance(&mut model, b"\x1b]0;");
    assert_eq!(classify(App::Codex, &model), Recognition::Unavailable);
    model.resize(0, 0);
    assert_eq!(classify(App::Codex, &model), Recognition::Unavailable);
}

fn decoration(app: App, model: &TerminalObservation) -> Option<Rect> {
    match classify(app, model) {
        Recognition::Tentative(targets) => targets.decoration,
        _ => None,
    }
}

fn repaint_directory(model: &mut TerminalObservation, row: u16, column: u16, path: &str) {
    let (cursor_row, cursor_column) = model.view().unwrap().cursor();
    advance(
        model,
        format!(
            "\x1b[{};{}H\x1b[K{path}\x1b[{};{}H",
            row + 1,
            column + 1,
            cursor_row + 1,
            cursor_column + 1,
        )
        .as_bytes(),
    );
}

#[test]
fn welcome_directory_preserves_targets_with_printable_path_names() {
    for (app, fixture, directory_row) in [
        (App::Claude, CURRENT_CLAUDE, 3),
        (App::Codex, CURRENT_CODEX, 2),
    ] {
        let mut model = replay(fixture, usize::MAX, usize::MAX);
        let Recognition::Tentative(before) = classify(app, &model) else {
            panic!("missing initial welcome for {app:?}");
        };
        assert!(before.decoration.is_some());
        for (path, field) in [
            ("/tmp/Project A", "/tmp/Project A"),
            ("/tmp/Project  A", "~/Project  A"),
            ("/tmp/Project  A", "~/Project\x1b[2CA"),
            ("/tmp/中文/Cafe\u{301} (v2)", "~/中文/Cafe\u{301} (v2)"),
        ] {
            let directory = WelcomeDirectory::new(Path::new(path), Some(Path::new("/tmp")));
            repaint_directory(&mut model, directory_row, before.title.column, field);
            assert_eq!(classify(app, &model), Recognition::Absent);
            let (Recognition::Tentative(after), _) =
                recognize_in_directory(app, model.view().as_ref(), Some(&directory))
            else {
                panic!("{app:?} did not recognize a welcome with {field:?}");
            };
            assert_eq!(
                (after.title, after.logo, after.decoration),
                (before.title, before.logo, before.decoration),
                "{app:?} changed welcome targets with {field:?}"
            );
        }
    }
}

#[test]
fn welcome_directory_rejects_missing_misaligned_or_incomplete_fields() {
    for (app, fixture, directory_row) in [
        (App::Claude, CURRENT_CLAUDE, 3),
        (App::Codex, CURRENT_CODEX, 2),
    ] {
        let mut model = replay(fixture, usize::MAX, usize::MAX);
        let Recognition::Tentative(before) = classify(app, &model) else {
            panic!("missing initial welcome for {app:?}");
        };
        let edge = (model.view().unwrap().columns() - before.title.column) as usize;
        let full_row = format!("/{}", "a".repeat(edge - 1));
        let wrapped = format!("{full_row}suffix");
        for (path, field) in [
            ("/tmp/Project A", ""),
            ("/tmp/Project A", "project/file"),
            ("/tmp/Project A", "~other/project"),
            ("/tmp/Project A", " /tmp/Project A"),
            ("/tmp/Project A", "/tmp/Other Project"),
            ("/tmp/Project A", "/tmp/Project A status"),
            ("/tmp/Project A", "/tmp/Project A\x1b[2Cstatus"),
            (&full_row, &full_row),
            (&wrapped, &wrapped),
        ] {
            let directory = WelcomeDirectory::new(Path::new(path), Some(Path::new("/tmp")));
            repaint_directory(&mut model, directory_row, before.title.column, field);
            assert_eq!(
                recognize_in_directory(app, model.view().as_ref(), Some(&directory)),
                (Recognition::Absent, "welcome_directory_unconfirmed"),
                "{app:?} recognized a welcome with {field:?}"
            );
        }
    }
}

#[test]
fn current_codex_requires_loaded_directory_and_structured_version() {
    let loading = replay(CURRENT_CODEX, 10, usize::MAX);
    assert_eq!(classify(App::Codex, &loading), Recognition::Absent);
    let mut ready = replay(CURRENT_CODEX, usize::MAX, usize::MAX);
    assert_eq!(decoration(App::Codex, &ready), Some(rect(1, 4, 158, 49)));
    let mut changed = replay(CURRENT_CODEX, usize::MAX, usize::MAX);
    advance(&mut changed, b"\x1b[58;3H? for keybindings\x1b[56;3H");
    assert_eq!(decoration(App::Codex, &changed), Some(rect(1, 4, 158, 49)));
    advance(&mut changed, b"\x1b[4;1HStatus message\x1b[56;3H");
    assert_eq!(decoration(App::Codex, &changed), Some(rect(1, 5, 158, 48)));
    advance(&mut ready, b"\x1b[2;3H>_ OpenAI Codex (v0.172.1)\x1b[56;3H");
    assert_eq!(decoration(App::Codex, &ready), Some(rect(1, 4, 158, 49)));
    advance(&mut ready, b"\x1b[2;3H>_ OpenAI Codex (vX.172.1)\x1b[56;3H");
    assert_eq!(classify(App::Codex, &ready), Recognition::Absent);
}

#[test]
fn welcome_band_has_fixture_anchored_bounds_before_resize() {
    for (app, fixture, event, expected) in [
        (App::Claude, CLAUDE, 34, rect(1, 8, 116, 15)),
        (App::Claude, CLAUDE, 41, rect(1, 8, 236, 45)),
        (App::Codex, CODEX, 34, rect(1, 4, 236, 48)),
    ] {
        let model = replay(fixture, event, usize::MAX);
        assert_eq!(
            decoration(app, &model),
            Some(expected),
            "{app:?} event {event}"
        );
    }
    // This welcome has a shifted title and a visible quota badge. The
    // decoration ends above that badge.
    let model = replay(CODEX, 137, usize::MAX);
    assert!(matches!(
        classify(App::Codex, &model),
        Recognition::Tentative(_)
    ));
    assert_eq!(decoration(App::Codex, &model), Some(rect(1, 5, 116, 46)));
}

#[test]
fn welcome_band_revokes_on_cells_cursor_anchor_or_geometry_changes() {
    for edit in [
        b"\x1b7\x1b[10;10HX\x1b8".as_slice(),
        b"\x1b7\x1b[10;10H\x1b[41m \x1b[0m\x1b8",
        b"\x1b[10;10H",
        b"\x1b7\x1b[3;1H\x1b[2K\x1b8",
    ] {
        let mut model = replay(CODEX, 34, usize::MAX);
        assert!(decoration(App::Codex, &model).is_some());
        advance(&mut model, edit);
        assert_eq!(decoration(App::Codex, &model), None, "{edit:?}");
    }

    let mut model = replay(CLAUDE, 34, usize::MAX);
    assert!(decoration(App::Claude, &model).is_some());
    advance(&mut model, b"\x1b7\x1b[15;6HX\x1b8");
    assert!(matches!(
        classify(App::Claude, &model),
        Recognition::Tentative(_)
    ));
    assert_eq!(decoration(App::Claude, &model), None);

    let mut model = replay(CODEX, 34, usize::MAX);
    model.resize(28, 100);
    assert_eq!(decoration(App::Codex, &model), None);
}

fn guide() -> TerminalObservation {
    let mut model = TerminalObservation::new(62, 272);
    advance(
        &mut model,
        concat!(
            "\x1b[?1049h\x1b[?2026h\x1b[2J",
            "\x1b[2;3H>_ OpenAI Codex (v0.172.0)",
            "\x1b[3;6H/private/tmp/example",
            "\x1b[5;3HTo get started, describe a task or try one of these commands:",
            "\x1b[7;3H/init - create an AGENTS.md file with instructions for Codex",
            "\x1b[8;3H/status - show current session configuration",
            "\x1b[9;3H/permissions - choose what Codex is allowed to do",
            "\x1b[10;3H/model - choose what model and reasoning effort to use",
            "\x1b[11;3H/review - review any changes and find issues",
            "\x1b[59;1H› Ask Codex to do anything",
            "\x1b[61;3HExample model · Read Only · never",
            "\x1b[62;3H← for agents · ? for shortcuts",
        )
        .as_bytes(),
    );
    model
}

#[test]
fn codex_delayed_welcome_protects_getting_started_and_quota_notices() {
    for (notice, expected_top, expected_height) in [(false, 12, 44), (true, 14, 41)] {
        let mut model = guide();
        if notice {
            advance(
                &mut model,
                concat!(
                    "\x1b[13;1H⚠ Heads up, you have less than 25% of your weekly limit left. Run /status for a breakdown.",
                    "\x1b[57;208H⚠ weekly limit: only 3% left · resets at 18:00 on 2 Jan · /status",
                    "\x1b[62;249H⚠ 1 warning · f2 to view",
                ).as_bytes(),
            );
        }
        advance(&mut model, b"\x1b[59;3H\x1b[?2026l");
        let Recognition::Tentative(targets) = classify(App::Codex, &model) else {
            panic!(
                "expected the recorded Codex header and prompt (notice={notice}): {:?}",
                classify(App::Codex, &model)
            );
        };
        assert_eq!(
            targets.decoration,
            Some(rect(1, expected_top, 270, expected_height))
        );
        // A particle to the right of the placeholder changes between redraws.
        for particle in ["⠈", "⠒", " "] {
            let update = format!("\x1b[?2026h\x1b[59;100H{particle}\x1b[59;3H\x1b[?2026l");
            advance(&mut model, update.as_bytes());
            assert_eq!(
                locate_decoration(App::Codex, &model.view().unwrap()),
                Ok(rect(1, expected_top, 270, expected_height)),
            );
        }
        // The particle can replace the placeholder itself during the animation.
        advance(&mut model, "\x1b[59;1H\x1b[2K⠈⠒\x1b[59;3H".as_bytes());
        assert_eq!(
            locate_decoration(App::Codex, &model.view().unwrap()),
            Ok(rect(1, expected_top, 270, expected_height))
        );
        advance(
            &mut model,
            "\x1b[59;1H› Ask Codex to do anything\x1b[59;3H".as_bytes(),
        );
        // The live editor moves its cursor, replaces the placeholder, and
        // clears the left shortcut hint while the draft is being typed.
        advance(
            &mut model,
            b"\x1b[?2026h\x1b[59;3H\x1b[KpaneskinDraft\x1b[62;1H\x1b[32X\x1b[59;16H\x1b[?2026l",
        );
        assert_eq!(
            locate_decoration(App::Codex, &model.view().unwrap()),
            Ok(rect(1, expected_top, 270, expected_height)),
        );
        advance(&mut model, "\x1b[59;3H\x1b[K你好世界\x1b[59;11H".as_bytes());
        assert_eq!(
            locate_decoration(App::Codex, &model.view().unwrap()),
            Ok(rect(1, expected_top, 270, expected_height)),
        );
        if notice {
            // The footer badge is outside the drawing area.
            advance(&mut model, b"\x1b[57;1H\x1b[2K\x1b[59;3H");
            assert_eq!(
                locate_decoration(App::Codex, &model.view().unwrap()),
                Ok(rect(1, expected_top, 270, expected_height + 1))
            );
            continue;
        }
        // Typing a slash command outside the band leaves it usable.
        advance(&mut model, b"\x1b[59;3H\x1b[K/status\x1b[59;10H");
        assert!(locate_decoration(App::Codex, &model.view().unwrap()).is_ok());
        advance(&mut model, b"\x1b[59;3H\x1b[KpaneskinDraft\x1b[59;16H");
        advance(&mut model, b"\x1b[22;1HTranscript output\x1b[59;16H");
        let Recognition::Tentative(targets) = classify(App::Codex, &model) else {
            panic!("header and prompt remain recognized with transcript output");
        };
        assert_eq!(targets.decoration, None);
        advance(&mut model, b"\x1b[22;1H\x1b[2K\x1b[59;16H");
        assert_eq!(
            decoration(App::Codex, &model),
            Some(rect(1, expected_top, 270, expected_height))
        );
    }
}

#[test]
fn current_claude_keeps_welcome_band_during_logo_and_footer_updates() {
    let expected = Some(rect(1, 13, 158, 39));
    for cut in 8..=29 {
        let model = replay(CURRENT_CLAUDE, cut, usize::MAX);
        assert_eq!(decoration(App::Claude, &model), expected, "cut {cut}");
    }

    let mut model = replay(CURRENT_CLAUDE, usize::MAX, usize::MAX);
    advance(
        &mut model,
        b"\x1b[56;3Hdraftext\x1b[58;1H\x1b[2K\x1b[56;11H",
    );
    assert_eq!(decoration(App::Claude, &model), expected);
    advance(&mut model, b"\x1b[20;5HTranscript output\x1b[56;11H");
    assert_eq!(decoration(App::Claude, &model), None);
    advance(&mut model, b"\x1b[20;1H\x1b[2K\x1b[56;11H");
    assert_eq!(decoration(App::Claude, &model), expected);
}

#[test]
fn claude_composer_notice_stays_outside_the_welcome_band() {
    let mut model = replay(CURRENT_CLAUDE, usize::MAX, usize::MAX);
    let view = model.view().unwrap();
    let divider = (1..view.rows() - 1)
        .find(|&row| {
            view.cell(row, 0).is_some_and(|cell| cell.text == "─")
                && view.cell(row + 1, 0).is_some_and(|cell| cell.text == "❯")
        })
        .unwrap();
    let (cursor_row, cursor_column) = view.cursor();
    let repaint = |model: &mut TerminalObservation, row: u16, text: &str| {
        advance(
            model,
            format!(
                "\x1b[{};1H\x1b[0m\x1b[2K  {text}\x1b[{};{}H",
                row + 1,
                cursor_row + 1,
                cursor_column + 1
            )
            .as_bytes(),
        );
    };
    let status_row = divider - 1;
    repaint(&mut model, status_row, "◈ max · /effort");
    let original = decoration(App::Claude, &model).unwrap();
    let delayed =
        "tmux focus-events off · add 'set -g focus-events on' to ~/.tmux.conf and reattach fo…";
    repaint(&mut model, status_row, delayed);
    assert_eq!(decoration(App::Claude, &model), Some(original));

    // A second footer row reduces the available height independently of its wording.
    repaint(&mut model, status_row - 1, delayed);
    assert_eq!(
        decoration(App::Claude, &model),
        Some(Rect {
            height: original.height - 1,
            ..original
        })
    );
    repaint(
        &mut model,
        original.row + original.height / 2,
        "interior write",
    );
    assert_eq!(decoration(App::Claude, &model), None);
}

#[test]
fn current_title_context_arrives_after_its_source_read() {
    for (app, recording, first_event, title) in [
        (App::Codex, CURRENT_CODEX, 12, rect(5, 1, 12, 1)),
        (App::Claude, CURRENT_CLAUDE, 7, rect(11, 1, 11, 1)),
    ] {
        for events in 1..=first_event {
            assert!(
                !matches!(
                    classify(app, &replay(recording, events, usize::MAX)),
                    Recognition::Tentative(_)
                ),
                "premature context at {app:?} cut {events}"
            );
        }
        let model = replay(recording, first_event + 1, usize::MAX);
        let Recognition::Tentative(targets) = classify(app, &model) else {
            panic!("missing title at {app:?} event {first_event}");
        };
        assert_eq!(targets.title, title);
    }
}

#[test]
fn home_relative_codex_welcome_without_guide_protects_both_notices() {
    let mut model = TerminalObservation::new(67, 274);
    advance(&mut model, concat!(
        "\x1b[?1049h\x1b[2J\x1b[2;3H>_ OpenAI Codex (v0.172.0)",
        "\x1b[3;6H~/repo/example",
        "\x1b[5;1H⚠ Heads up, you have less than 5% of your weekly limit left. Run /status for a breakdown.",
        "\x1b[62;180H⚠ weekly limit: only 2% left",
        "\x1b[64;1H› Ask Codex to do anything\x1b[64;3H\x1b[?2026l",
    ).as_bytes());
    assert_eq!(
        locate_decoration(App::Codex, &model.view().unwrap()),
        Ok(rect(1, 6, 272, 54))
    );
    advance(&mut model, concat!(
        "\x1b[7;1H⚠ Heads up, you have less than 5% of your 5h limit left. Run /status for a breakdown.",
        "\x1b[9;1H⚠ Heads up, you have less than 3% of your weekly limit left. Run /status for a breakdown.",
        "\x1b[62;1H\x1b[2K\x1b[62;180H⚠ 5h limit: only 1% left · /status\x1b[64;3H",
    ).as_bytes());
    assert_eq!(
        locate_decoration(App::Codex, &model.view().unwrap()),
        Ok(rect(1, 10, 272, 50))
    );
    advance(&mut model, b"\x1b[20;5HTranscript");
    assert_eq!(decoration(App::Codex, &model), None);
}

#[test]
fn codex_guidance_and_composer_follow_the_rendered_layout() {
    let mut model = TerminalObservation::new(67, 160);
    advance(
        &mut model,
        concat!(
            "\x1b[?1049h\x1b[?2026h\x1b[2J",
            "\x1b[4;5H>_ OpenAI Codex (v1.2.3)",
            "\x1b[5;8H~/repo/example",
            "\x1b[8;3HThese commands can help you get started:",
            "\x1b[10;3H/status - current session details",
            "\x1b[11;3H/init - initialize the workspace",
            "\x1b[12;3H/help - display shortcuts",
            "\x1b[59;1H› draft first line",
            "\x1b[60;3Hsecond line",
            "\x1b[66;3H? for shortcuts",
            "\x1b[60;5H\x1b[?2026l",
        )
        .as_bytes(),
    );
    assert_eq!(decoration(App::Codex, &model), Some(rect(1, 13, 158, 43)));

    advance(&mut model, b"\x1b[25;5HTranscript output\x1b[60;5H");
    assert_eq!(decoration(App::Codex, &model), None);
}

#[test]
fn menu_vocabulary_in_a_codex_draft_does_not_hide_the_art() {
    let mut model = replay(CURRENT_CODEX, usize::MAX, usize::MAX);
    let before = decoration(App::Codex, &model).unwrap();
    advance(
        &mut model,
        b"\x1b[56;3HYes, I trust this folder. Show shortcuts to close transcript.\x1b[56;64H",
    );
    assert_eq!(decoration(App::Codex, &model), Some(before));
}

#[test]
fn wrapped_codex_quota_notice_stops_before_the_transcript() {
    let mut model = TerminalObservation::new(30, 50);
    let output = concat!(
        "\x1b[?1049h\x1b[?2026h\x1b[2J\x1b[2;2H>_ OpenAI Codex (v0.172.1)",
        "\x1b[3;5H~/workspace",
        "\x1b[5;1H⚠ Heads up, you have less than 5% of your",
        "\x1b[6;3Hweekly limit left. Run /status for a breakdown.",
        "\x1b[25;1H› draft\x1b[25;4H\x1b[?2026l",
    );
    advance(&mut model, output.as_bytes());
    assert!(decoration(App::Codex, &model).is_some());
    advance(&mut model, b"\x1b[13;3HUnrelated user transcript\x1b[25;4H");
    assert_eq!(decoration(App::Codex, &model), None);
}

#[test]
fn codex_welcome_band_tracks_arbitrary_edge_content() {
    let mut model = TerminalObservation::new(55, 187);
    advance(
        &mut model,
        concat!(
            "\x1b[?1049h\x1b[2J\x1b[2;3H>_ OpenAI Codex (v0.173.0)",
            "\x1b[3;6H~/repo/example\x1b[52;1H› Ask Codex to do anything\x1b[52;3H\x1b[?2026l",
        )
        .as_bytes(),
    );
    let before = decoration(App::Codex, &model).unwrap();
    advance(&mut model, b"\x1b[4;3Harbitrary status\x1b[52;3H");
    let after = decoration(App::Codex, &model).unwrap();
    assert_eq!(after.row, before.row + 1);
    assert_eq!(after.height + 1, before.height);
    advance(&mut model, b"\x1b[5;1Hanother arbitrary row\x1b[52;3H");
    assert_eq!(decoration(App::Codex, &model).unwrap().row, before.row + 2);
    advance(&mut model, b"\x1b[4;1H\x1b[2K\x1b[5;1H\x1b[2K\x1b[52;3H");
    assert_eq!(decoration(App::Codex, &model), Some(before));
}

#[test]
fn header_survives_a_reply_without_a_composer_and_yields_when_replaced() {
    for (app, fixture) in [(App::Codex, CURRENT_CODEX), (App::Claude, CURRENT_CLAUDE)] {
        let mut model = replay(fixture, usize::MAX, usize::MAX);
        let Recognition::Tentative(before) = classify(app, &model) else {
            panic!("missing initial header for {app:?}");
        };
        assert!(before.decoration.is_some());
        advance(&mut model, b"\x1b[12;1H\x1b[JFirst reply");
        let Recognition::Tentative(during) = classify(app, &model) else {
            panic!("reply removed the header for {app:?}");
        };
        assert_eq!((during.title, during.logo), (before.title, before.logo));
        assert_eq!(during.decoration, None);
        advance(&mut model, b"\x1b[2J\x1b[1;1HAssistant response\x1b[3;3H>_ OpenAI Codex (v1.2.3)\x1b[4;6H~/project");
        assert_eq!(classify(app, &model), Recognition::Absent);
    }
}

#[path = "properties/welcome.rs"]
mod welcome;
