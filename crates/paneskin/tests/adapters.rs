#![cfg(feature = "graphics-lab")]

use base64::{Engine, engine::general_purpose::STANDARD};
use paneskin::adapters::{App, Recognition, Rect, Targets, recognize};
use paneskin_runtime::observation::{TerminalObservation, Uncertainty};
use serde_json::Value;

const CLAUDE: &str = include_str!(
    "../../../docs/evidence/cli-observation-fixtures/claude/main-resize-exit.events.json"
);
const CODEX: &str = include_str!(
    "../../../docs/evidence/cli-observation-fixtures/codex/main-menu-resize-exit.events.json"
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
                    model.as_mut().unwrap().advance(chunk);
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
        "recording exceeds prediction budget"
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
}

#[test]
fn claude_logo_padding_cannot_include_unrecognized_content() {
    let mut model = replay(CLAUDE, usize::MAX, 5561);
    model.advance(b"\x1b[4;9HX");
    assert_eq!(classify(App::Claude, &model), Recognition::Absent);
}

#[test]
fn duplicate_headers_and_wide_or_combining_cells_never_match() {
    let mut model = replay(CODEX, usize::MAX, 2419);
    model.advance(b"\x1b[7;3H>_ OpenAI Codex (v0.167.1)\x1b[K");
    assert_eq!(classify(App::Codex, &model), Recognition::Ambiguous);

    for edit in ["\x1b[2;6H中", "\x1b[2;6HO\u{301}"] {
        let mut model = replay(CODEX, usize::MAX, 2419);
        model.advance(edit.as_bytes());
        assert_eq!(classify(App::Codex, &model), Recognition::Absent);
    }
}

#[test]
fn unavailable_prediction_and_partial_controls_cannot_match() {
    assert_eq!(recognize(App::Codex, None), Recognition::Unavailable);
    let mut model = replay(CODEX, usize::MAX, 2419);
    model.advance(b"\x1b[?2026h");
    assert_eq!(classify(App::Codex, &model), Recognition::Unavailable);
    model.advance(b"\x1b[?2026l");
    assert!(matches!(
        classify(App::Codex, &model),
        Recognition::Tentative(_)
    ));
    model.advance(b"\x1b]0;");
    assert_eq!(classify(App::Codex, &model), Recognition::Unavailable);
    model.resize(0, 0);
    assert_eq!(classify(App::Codex, &model), Recognition::Unavailable);
}
