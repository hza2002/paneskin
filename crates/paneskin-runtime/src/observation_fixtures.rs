//! Regression against reviewed output and independently archived vt100 predictions.
//! Agreement is not a real-terminal pixel oracle or target authorization.
use super::*;
use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

fn check_prediction(model: &TerminalObservation, expected: &Value, context: &str) {
    assert_eq!(model.status().disabled, None, "{context}");
    assert!(
        model
            .status()
            .uncertainty
            .contains(Uncertainty::INITIAL_SCREEN)
    );
    assert!(
        model
            .status()
            .uncertainty
            .contains(Uncertainty::PARSER_GAPS)
    );
    let view = model.view().unwrap();
    let cells: Vec<Vec<(&str, u8)>> = (0..view.rows())
        .map(|row| {
            (0..view.columns())
                .map(|col| {
                    let cell = view.cell(row, col).unwrap();
                    (cell.text, cell.width)
                })
                .collect()
        })
        .collect();
    let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&cells).unwrap()));
    let reference = &expected["vt100"];
    assert_eq!(
        hash,
        reference["cells_sha256"].as_str().unwrap(),
        "{context}"
    );
    assert_eq!(
        view.cursor(),
        (
            reference["cursor"][1].as_u64().unwrap() as u16,
            reference["cursor"][0].as_u64().unwrap() as u16,
        ),
        "{context}"
    );
    assert_eq!(
        view.alternate(),
        reference["alternate"].as_bool().unwrap(),
        "{context}"
    );
}

#[test]
fn sanitized_cli_outputs_match_archived_predictions_at_every_event() {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/evidence/cli-observation-fixtures");
    for (application, name) in [
        ("codex", "startup-resize"),
        ("codex", "menu-resize-exit"),
        ("codex", "brand-reply"),
        ("codex", "main-menu-resize-exit"),
        ("claude", "trust-resize"),
        ("claude", "main-resize-exit"),
    ] {
        let source =
            std::fs::read(root.join(application).join(format!("{name}.events.json"))).unwrap();
        let reports = root
            .join("replay")
            .join(format!("results-{application}"))
            .join(name);
        let manifest: Value =
            serde_json::from_slice(&std::fs::read(reports.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&source)),
            manifest["source_sha256"]
        );
        let events: Vec<Value> = serde_json::from_slice(&source).unwrap();
        let report: Value =
            serde_json::from_slice(&std::fs::read(reports.join("original.json")).unwrap()).unwrap();
        let checkpoints = report["checkpoints"].as_array().unwrap();
        let outputs = report["output_event_summaries"].as_array().unwrap();
        assert!(!outputs.is_empty(), "empty fixture cannot pass");
        for fragment in [MAX_FEED, 1, 7] {
            let mut model: Option<TerminalObservation> = None;
            let mut bytes = 0;
            let mut checked_outputs = 0;
            for (index, event) in events.iter().enumerate() {
                let context = format!("{application}/{name} event={index} fragment={fragment}");
                for checkpoint in checkpoints
                    .iter()
                    .filter(|c| c["event_index"] == index && c["phase"] == "before_resize")
                {
                    check_prediction(model.as_ref().unwrap(), checkpoint, &context);
                }
                match event["kind"].as_str().unwrap() {
                    "resize" => {
                        let rows = event["rows"].as_u64().unwrap() as u16;
                        let columns = event["columns"].as_u64().unwrap() as u16;
                        if let Some(model) = &mut model {
                            model.resize(rows, columns);
                            assert!(model.status().uncertainty.contains(Uncertainty::RESIZED));
                        } else {
                            model = Some(TerminalObservation::new(rows, columns));
                        }
                    }
                    "output" => {
                        let data = base64::engine::general_purpose::STANDARD
                            .decode(event["base64"].as_str().unwrap())
                            .unwrap();
                        let model = model.as_mut().unwrap();
                        for chunk in data.chunks(fragment) {
                            model.advance_with_clock(chunk, || std::time::Duration::ZERO);
                        }
                        bytes += data.len() as u64;
                        assert_eq!(model.status().observed_bytes, bytes);
                        let reference = outputs.iter().find(|v| v["event_index"] == index).unwrap();
                        check_prediction(model, reference, &context);
                        checked_outputs += 1;
                    }
                    // Recorded replies/actions are not application output.
                    "scripted_action" | "synthetic_terminal_reply" | "stop" => {}
                    _ => panic!("unexpected fixture event"),
                }
                for checkpoint in checkpoints
                    .iter()
                    .filter(|c| c["event_index"] == index && c["phase"] != "before_resize")
                {
                    check_prediction(model.as_ref().unwrap(), checkpoint, &context);
                }
            }
            assert_eq!(checked_outputs, outputs.len());
            check_prediction(model.as_ref().unwrap(), checkpoints.last().unwrap(), name);
        }
    }
}
