//! Private-PTY integration entry used by tests/owned_playback_smoke.py.

use paneskin::adapters::{App, locate_decoration};
use paneskin_runtime::{
    CellRegion, OwnedCopy, OwnedCopyFrame, OwnedCopyLine, OwnedCopySpan, OwnedHeroSizing,
    OwnedMedia, OwnedTargets, OwnedTheme, SessionExit,
    assets::{store::BuildKey, worker::AssetSource},
    monitor_entry,
    observation::PredictionView,
    playback::FrameRate,
    run_owned,
};
use serde_json::json;
use std::{env, ffi::OsString, fs, path::PathBuf, process};

fn locate(view: &PredictionView<'_>) -> Result<OwnedTargets, &'static str> {
    let rect = locate_decoration(App::Codex, view)?;
    Ok(OwnedTargets {
        decoration: Some(CellRegion {
            column: rect.column,
            row: rect.row,
            width: rect.width,
            height: rect.height,
        }),
        badge: None,
        title: None,
    })
}

fn exit(status: SessionExit) -> ! {
    if let Some(code) = status.code() {
        process::exit(code);
    }
    process::exit(128 + status.signal().expect("child exit reason"));
}

fn main() {
    if let Some(status) = monitor_entry() {
        exit(status.expect("private PTY monitor"));
    }

    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let [cache, build_key, child, summary_path, rate_mode] = args.as_slice() else {
        panic!("expected CACHE BUILD_KEY CHILD SUMMARY RATE_MODE");
    };
    let rate = FrameRate::new(10, 1).unwrap();
    let (terminal_ceiling, host_ceiling) = match rate_mode.to_str() {
        Some("known" | "native-copy") => (Some(rate), Some(rate)),
        Some("unknown-terminal") => (None, Some(rate)),
        Some("unknown-host") => (Some(rate), None),
        _ => panic!("unexpected fixture rate mode"),
    };
    let theme = OwnedTheme {
        cache: PathBuf::from(cache),
        source: AssetSource::Build(BuildKey::parse(build_key.to_str().unwrap()).unwrap()),
        copy: (rate_mode == "native-copy").then(|| OwnedCopy {
            minimum_columns: 16,
            padding_top: 1,
            padding_bottom: 1,
            gap: 1,
            rows: 1,
            sample: Box::new(|elapsed, _, area| {
                Some(OwnedCopyFrame {
                    lines: vec![OwnedCopyLine {
                        row: area.row,
                        column: area.column,
                        spans: vec![OwnedCopySpan {
                            text: if elapsed < 80_000 {
                                "                ".into()
                            } else {
                                "盤古 NATIVE COPY".into()
                            },
                            foreground: [229, 32, 38],
                            bold: true,
                        }],
                    }],
                    next_change_us: (elapsed < 80_000).then_some(80_000),
                })
            }),
        }),
        badge: None,
        title: None,
        media: OwnedMedia::Animated {
            intro: "intro".into(),
            idle: "idle".into(),
            intro_rate: rate,
            idle_rate: rate,
            terminal_ceiling,
            host_ceiling,
        },
        hero_sizing: OwnedHeroSizing::Native {
            allow_integer_upscale: false,
        },
        variants: Vec::new(),
        locate,
    };
    let status = run_owned(child, &[], theme).expect("private PTY session");
    let summary = status.owned_summary().expect("owned session summary");
    fs::write(
        summary_path,
        json!({
            "query_acknowledged": summary.query_acknowledged,
            "allocation_acknowledged": summary.allocation_acknowledged,
            "placement_acknowledged": summary.placement_acknowledged,
            "copy_updates_acknowledged": summary.copy_updates_acknowledged,
            "frame_updates_acknowledged": summary.frame_updates_acknowledged,
            "removal_barrier_observed": summary.removal_barrier_observed,
        })
        .to_string(),
    )
    .expect("write fixture outcome");
    exit(status);
}
