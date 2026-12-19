//! Metamorphic checks on terminal cells. Only a completed, unambiguous
//! welcome may regain its band after an interior overwrite.
use super::*;

fn check_guide(update: &str) {
    let mut model = guide();
    advance(&mut model, b"\x1b[59;3H\x1b[?2026l");
    advance(&mut model, update.as_bytes());
    let expected = Some(rect(1, 12, 270, 44));
    assert_eq!(decoration(App::Codex, &model), expected, "{update:?}");
    advance(&mut model, b"\x1b7\x1b[30;10HX\x1b8");
    assert_eq!(decoration(App::Codex, &model), None);
    advance(&mut model, b"\x1b7\x1b[30;1H\x1b[2K\x1b8");
    assert_eq!(decoration(App::Codex, &model), expected);
}

#[test]
fn delayed_guide_reserves_every_quota_notice() {
    for percent in [1, 9, 10, 25, 99] {
        let mut model = guide();
        advance(&mut model, format!(
            "\x1b[13;1H⚠ Heads up, you have less than {percent}% of your weekly limit left. Run /status for a breakdown.\
             \x1b[57;208H⚠ weekly limit: only {percent}% left · /status\x1b[59;3H\x1b[?2026l"
        ).as_bytes());
        assert_eq!(
            decoration(App::Codex, &model),
            Some(rect(1, 14, 270, 41)),
            "{percent}"
        );
    }
}

#[test]
fn draft_cursor_motion_preserves_guide() {
    for length in 1..=16 {
        check_guide(&format!(
            "\x1b[59;3H\x1b[K{}\x1b[62;1H\x1b[32X\x1b[59;{}H",
            "a".repeat(length),
            length + 3
        ));
    }
}

#[test]
fn trailing_particles_preserve_guide() {
    for column in [32, 80, 100, 200, 270] {
        for particle in ['⠁', '⠈', '⠒', '⣿'] {
            check_guide(&format!("\x1b[59;{column}H{particle}\x1b[59;3H"));
        }
    }
}

#[test]
fn animated_prompt_preserves_guide() {
    for dot in 0..8 {
        let particle = char::from_u32(0x2800 | (1 << dot)).unwrap();
        check_guide(&format!("\x1b[59;1H\x1b[2K{particle}⠒\x1b[59;3H"));
    }
}

#[test]
fn slash_drafts_outside_guide_are_irrelevant() {
    for command in ["/status", "/model", "/review", "/init"] {
        check_guide(&format!(
            "\x1b[59;3H\x1b[K{command}\x1b[59;{}H",
            command.len() + 3
        ));
    }
}

#[test]
fn startup_survives_rechunking() {
    for (app, fixture, expected) in [
        (App::Codex, CURRENT_CODEX, rect(1, 4, 158, 49)),
        (App::Claude, CURRENT_CLAUDE, rect(1, 13, 158, 39)),
    ] {
        for width in [1, 7, 31, 128] {
            let events: Vec<Value> = serde_json::from_str(fixture).unwrap();
            let mut model = TerminalObservation::new(58, 160);
            for event in events {
                if event["kind"] == "output" {
                    let bytes = STANDARD.decode(event["base64"].as_str().unwrap()).unwrap();
                    for chunk in bytes.chunks(width) {
                        advance(&mut model, chunk);
                    }
                }
            }
            assert!(model.view().is_some());
            assert_eq!(
                decoration(app, &model),
                Some(expected),
                "{app:?} width={width}"
            );
        }
    }
}

fn quota_welcome(notices: u16, period: &str) -> TerminalObservation {
    let mut model = TerminalObservation::new(67, 274);
    advance(
        &mut model,
        "\x1b[?1049h\x1b[2J\x1b[2;3H>_ OpenAI Codex (v0.172.0)\x1b[3;6H~/repo/example".as_bytes(),
    );
    for index in 0..notices {
        advance(&mut model, format!("\x1b[{};1H⚠ Heads up, you have less than 5% of your {period} limit left. Run /status for a breakdown.", 5+index*2).as_bytes());
    }
    advance(&mut model, format!("\x1b[62;180H⚠ {period} limit: only 2% left\x1b[64;1H› Ask Codex to do anything\x1b[64;3H\x1b[?2026l").as_bytes());
    model
}

#[test]
fn home_welcome_keeps_both_notices_protected() {
    for column in [1, 42, 137, 252] {
        let mut model = quota_welcome(1, "weekly");
        assert_eq!(decoration(App::Codex, &model), Some(rect(1, 6, 272, 54)));
        advance(
            &mut model,
            format!("\x1b[20;{column}HTranscript\x1b[64;3H").as_bytes(),
        );
        assert_eq!(decoration(App::Codex, &model), None);
    }
}

#[test]
fn each_additional_quota_notice_moves_only_the_top_edge() {
    for count in 1..=3 {
        for period in ["weekly", "5h"] {
            let top = 4 + count * 2;
            assert_eq!(
                decoration(App::Codex, &quota_welcome(count, period)),
                Some(rect(1, top, 272, 60 - top)),
                "{count} {period}"
            );
        }
    }
}

#[test]
fn version_components_do_not_pin_the_layout() {
    for version in ["0.172.1", "0.173.0", "1.0.0", "2.3.456"] {
        let mut model = replay(CURRENT_CODEX, usize::MAX, usize::MAX);
        let before = decoration(App::Codex, &model).unwrap();
        advance(
            &mut model,
            format!("\x1b7\x1b[2;3H\x1b[K>_ OpenAI Codex (v{version})\x1b8").as_bytes(),
        );
        assert_eq!(decoration(App::Codex, &model), Some(before), "{version}");
        advance(&mut model, b"\x1b7\x1b[2;20HX\x1b8");
        assert_eq!(decoration(App::Codex, &model), None);
    }
}

#[test]
fn composer_guidance_is_independent_of_its_wording() {
    let mut model = replay(CURRENT_CLAUDE, usize::MAX, usize::MAX);
    for width in [1, 12, 40, 95, 150] {
        advance(
            &mut model,
            format!("\x1b7\x1b[54;1H\x1b[2K  {}\x1b8", "x".repeat(width)).as_bytes(),
        );
        assert_eq!(
            decoration(App::Claude, &model),
            Some(rect(1, 13, 158, 39)),
            "width={width}"
        );
    }
}

#[test]
fn contiguous_edge_rows_shrink_the_band_reversibly() {
    let mut model = replay(CURRENT_CODEX, usize::MAX, usize::MAX);
    let before = decoration(App::Codex, &model).unwrap();
    for rows in 1..=6 {
        advance(
            &mut model,
            format!("\x1b7\x1b[{};3HStatus\x1b8", rows + 3).as_bytes(),
        );
        assert_eq!(
            decoration(App::Codex, &model),
            Some(Rect {
                row: before.row + rows,
                height: before.height - rows,
                ..before
            })
        );
    }
    for row in 4..=9 {
        advance(
            &mut model,
            format!("\x1b7\x1b[{row};1H\x1b[2K\x1b8").as_bytes(),
        );
    }
    assert_eq!(decoration(App::Codex, &model), Some(before));
}

#[test]
fn replies_revoke_the_band_independently_of_the_header() {
    for (app, fixture) in [(App::Codex, CURRENT_CODEX), (App::Claude, CURRENT_CLAUDE)] {
        for row in [15, 25, 35, 45] {
            let mut model = replay(fixture, usize::MAX, usize::MAX);
            let Recognition::Tentative(start) = classify(app, &model) else {
                panic!("missing welcome")
            };
            advance(&mut model, format!("\x1b[{row};1H\x1b[JReply").as_bytes());
            let Recognition::Tentative(after) = classify(app, &model) else {
                panic!("header lost on {app:?} reply at {row}")
            };
            assert_eq!(
                (after.title, after.logo, after.decoration),
                (start.title, start.logo, None)
            );
        }
    }
}

#[test]
fn extra_claude_footer_row_shifts_the_composer_boundary() {
    for status in ["model", "model · branch", "model · branch · 100%"] {
        let mut model = replay(CURRENT_CLAUDE, usize::MAX, usize::MAX);
        let before = decoration(App::Claude, &model).unwrap();
        // Delete one blank line above the composer to make room for the status.
        advance(
            &mut model,
            format!("\x1b[52;1H\x1b[M\x1b[58;1H{status}\x1b[55;3H").as_bytes(),
        );
        assert_eq!(
            decoration(App::Claude, &model),
            Some(Rect {
                height: before.height - 1,
                ..before
            })
        );
    }
}

#[test]
fn multiline_drafts_preserve_only_unambiguous_guidance_bands() {
    for shift in 0..=4 {
        for gap in [2, 3] {
            let mut model = TerminalObservation::new(67, 160);
            let update = format!(
                "\x1b[?1049h\x1b[?2026h\x1b[2J\x1b[{};5H>_ OpenAI Codex (v0.172.0)\x1b[{};8H~/repo/example\
            \x1b[{};3HThese commands can help you get started:\x1b[{};3H/status - current session details\
            \x1b[{};3H/init - initialize the workspace\x1b[{};3H/help - display shortcuts\
            \x1b[59;1H› draft first line\x1b[60;3Hsecond line\x1b[66;3H? for shortcuts\x1b[60;5H\x1b[?2026l",
                4 + shift,
                5 + shift,
                6 + shift + gap,
                10 + shift,
                11 + shift,
                12 + shift
            );
            advance(&mut model, update.as_bytes());
            // Three blank rows leave room for another band with both gutters.
            let expected = (gap == 2).then_some(rect(1, 13 + shift, 158, 43 - shift));
            assert_eq!(
                decoration(App::Codex, &model),
                expected,
                "shift={shift} gap={gap}"
            );
        }
    }
}

#[test]
fn claude_header_tracks_the_indent_of_its_model_and_directory() {
    for indent in [1, 2, 4, 8] {
        let mut model = replay(CURRENT_CLAUDE, usize::MAX, usize::MAX);
        let Recognition::Tentative(before) = classify(App::Claude, &model) else {
            panic!("missing recorded header")
        };
        for row in before.title.row..before.title.row + 3 {
            advance(
                &mut model,
                format!("\x1b7\x1b[{};1H\x1b[{indent}@\x1b8", row + 1).as_bytes(),
            );
        }
        let Recognition::Tentative(after) = classify(App::Claude, &model) else {
            panic!("lost header after indent {indent}")
        };
        assert_eq!(after.title.column, before.title.column + indent);
        assert_eq!(after.logo.column, before.logo.column + indent);
        assert_eq!(after.decoration, before.decoration);
    }
}

#[test]
fn directory_gaps_are_cell_based_and_exact() {
    for (app, fixture, row) in [
        (App::Claude, CURRENT_CLAUDE, 3),
        (App::Codex, CURRENT_CODEX, 2),
    ] {
        let mut model = replay(fixture, usize::MAX, usize::MAX);
        let Recognition::Tentative(start) = classify(app, &model) else {
            panic!("missing welcome")
        };
        for gap in 1..=8 {
            let path = format!("/tmp/Project{}A", " ".repeat(gap));
            let directory = WelcomeDirectory::new(Path::new(&path), Some(Path::new("/tmp")));
            for delta in [0, 1] {
                let field = format!("~/Project\x1b[{}CA", gap + delta);
                repaint_directory(&mut model, row, start.title.column, &field);
                let (state, _) =
                    recognize_in_directory(app, model.view().as_ref(), Some(&directory));
                if delta == 0 {
                    let Recognition::Tentative(after) = state else {
                        panic!("lost {app:?} directory gap {gap}")
                    };
                    assert_eq!(
                        (after.title, after.logo, after.decoration),
                        (start.title, start.logo, start.decoration)
                    );
                } else {
                    assert_eq!(state, Recognition::Absent);
                }
            }
        }
    }
}
