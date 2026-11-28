#![cfg(feature = "graphics-lab")]

use std::time::Duration;

use paneskin::adapters::{App, Recognition, Rect, locate_decoration, recognize};
use paneskin_runtime::observation::TerminalObservation;

fn write(model: &mut TerminalObservation, bytes: &str) {
    model.advance_with_clock(bytes.as_bytes(), || Duration::ZERO);
}

#[test]
fn claude_derives_title_and_multiline_composer_from_current_screen() {
    let mut model = TerminalObservation::new(38, 95);
    let divider = "─".repeat(95);
    write(
        &mut model,
        &format!(
            concat!(
                "\x1b[?1049h\x1b[?2026h\x1b[2J\x1b[3;14HClaude Code v3.40.8-rc.1",
                "\x1b[4;3H▝▜██████▀\x1b[4;14HExample model",
                "\x1b[5;3H ▝▝   ▝▝ \x1b[5;14H~/workspace",
                "\x1b[8;1H▎ Auto mode is available.",
                "\x1b[9;1H▎ This startup callout wraps here.",
                "\x1b[31;1H◈ max · /effort\x1b[32;1H{0}",
                "\x1b[33;1H❯ Draft\x1b[34;3Hsecond line",
                "\x1b[35;1H{0}\x1b[36;1HCustom status",
                "\x1b[37;1HMore footer output\x1b[34;14H\x1b[?2026l",
            ),
            divider
        ),
    );
    let view = model.view().unwrap();
    let Recognition::Tentative(targets) = recognize(App::Claude, Some(&view)) else {
        panic!(
            "expected complete welcome header and composer: {:?}",
            locate_decoration(App::Claude, &view)
        );
    };
    assert_eq!(
        targets.title,
        Rect {
            column: 13,
            row: 2,
            width: 11,
            height: 1,
        }
    );
    assert_eq!(
        targets.logo,
        Rect {
            column: 2,
            row: 2,
            width: 9,
            height: 3,
        }
    );
    let band = targets.decoration.unwrap();
    assert_eq!(band.row, 10);
    assert!(band.row + band.height <= 30);

    write(&mut model, "\x1b[18;5HTranscript output\x1b[34;14H");
    assert_eq!(
        locate_decoration(App::Claude, &model.view().unwrap()),
        Err("band_occupied")
    );
    write(&mut model, "\x1b[18;1H\x1b[2K\x1b[34;14H");
    assert_eq!(
        locate_decoration(App::Claude, &model.view().unwrap()),
        Ok(band)
    );

    // A second possible composer makes the decoration target ambiguous.
    write(
        &mut model,
        &format!("\x1b[23;1H{divider}\x1b[24;1H❯\x1b[25;1H{divider}\x1b[34;14H"),
    );
    assert!(locate_decoration(App::Claude, &model.view().unwrap()).is_err());
}
