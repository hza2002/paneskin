#![cfg(feature = "graphics-lab")]

use std::time::Duration;

use paneskin::themes::{
    huawei::{Locale, Palette, content},
    huawei_copy::{Line, sample},
};
use paneskin_runtime::playback::{Clip, Component, PauseReason, Phase, Playback};
use unicode_width::UnicodeWidthStr;

fn text(line: &Line) -> String {
    line.spans.iter().map(|span| span.text.as_str()).collect()
}

#[test]
fn every_authored_combination_preserves_text_width_and_styles() {
    for app in ["claude", "codex"] {
        for locale in [Locale::ZhHant, Locale::ZhHans] {
            for palette in [Palette::Dark, Palette::Light] {
                let content = content(app, Some(locale), palette).unwrap();
                let hidden = sample(&content.copy, 0, true, 4, 12, 40).unwrap();
                let settled = sample(&content.copy, 4_050_000, true, 4, 12, 40).unwrap();
                for ((hidden, shown), source) in hidden
                    .lines
                    .iter()
                    .zip(&settled.lines)
                    .zip(&content.copy.lines)
                {
                    assert!(text(hidden).trim().is_empty());
                    assert_eq!(text(shown), source.text);
                    assert_eq!(text(hidden).width(), source.text.width());
                    assert_eq!(hidden.column, shown.column);
                    assert!(shown.column >= 4);
                    assert!(usize::from(shown.column) + source.text.width() <= 44);
                    assert_eq!(shown.spans.len(), 1);
                    assert_eq!(shown.spans[0].foreground, source.foreground);
                    assert_eq!(shown.spans[0].bold, source.bold);
                }
            }
        }
    }
}

#[test]
fn copy_uses_paused_artwork_time_and_reveals_during_intro_quiet_hold() {
    let content = content("claude", None, Palette::Dark).unwrap();
    // The prebuilt intro includes its eight-second settled hold. Copy must
    // reveal during that hold rather than wait for the player's Idle phase.
    let component = Component::new(
        Some(Clip::new(vec![Duration::from_millis(2950), Duration::from_secs(8)]).unwrap()),
        Some(Clip::new(vec![Duration::from_secs(2), Duration::from_secs(6)]).unwrap()),
    )
    .unwrap();
    let mut playback = Playback::new(vec![component], Duration::ZERO).unwrap();
    playback.presented(Duration::ZERO).unwrap();
    let now = Duration::from_micros(3_300_066);
    let active = playback.sample(now).unwrap();
    assert_eq!(active.frames[0].phase, Phase::Intro);
    assert_eq!(active.frames[0].sample, 1);
    let frame = sample(
        &content.copy,
        active.elapsed.as_micros() as u64,
        true,
        0,
        0,
        40,
    )
    .unwrap();
    assert!(!text(&frame.lines[1]).trim().is_empty());
    assert!(text(&frame.lines[2]).trim().is_empty());

    playback.pause(PauseReason::TargetAbsent, now).unwrap();
    let later = Duration::from_secs(100);
    assert_eq!(playback.sample(later).unwrap().elapsed, active.elapsed);
    playback.resume(PauseReason::TargetAbsent, later).unwrap();
    let held = playback.sample(later).unwrap();
    assert_eq!(held.elapsed, active.elapsed);
    assert_eq!(
        sample(
            &content.copy,
            held.elapsed.as_micros() as u64,
            true,
            0,
            0,
            40
        )
        .unwrap(),
        frame
    );
    playback.presented(later).unwrap();
    let resumed = playback
        .sample(later + Duration::from_micros(16_667))
        .unwrap();
    assert_eq!(
        resumed.elapsed,
        active.elapsed + Duration::from_micros(16_667)
    );
}
