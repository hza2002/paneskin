//! Private-PTY integration entry used by tests/owned_playback_smoke.py.

use paneskin::adapters::{App, Recognition, recognize};
use paneskin_runtime::{
    CellRegion, OwnedMedia, OwnedTheme, SessionExit,
    assets::{store::BuildKey, worker::AssetSource},
    monitor_entry,
    observation::PredictionView,
    playback::FrameRate,
    run_owned,
};
use serde_json::json;
use std::{env, ffi::OsString, fs, path::PathBuf, process};

fn locate(view: &PredictionView<'_>) -> Option<CellRegion> {
    let Recognition::Tentative(targets) = recognize(App::Codex, Some(view)) else {
        return None;
    };
    let rect = targets.decoration?;
    Some(CellRegion {
        column: rect.column,
        row: rect.row,
        width: rect.width,
        height: rect.height,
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
        Some("known") => (Some(rate), Some(rate)),
        Some("unknown-terminal") => (None, Some(rate)),
        Some("unknown-host") => (Some(rate), None),
        _ => panic!("unexpected fixture rate mode"),
    };
    let theme = OwnedTheme {
        cache: PathBuf::from(cache),
        source: AssetSource::Build(BuildKey::parse(build_key.to_str().unwrap()).unwrap()),
        media: OwnedMedia::Animated {
            intro: "intro".into(),
            idle: "idle".into(),
            intro_rate: rate,
            idle_rate: rate,
            terminal_ceiling,
            host_ceiling,
        },
        allow_integer_upscale: false,
        variant: "small".into(),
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
            "frame_updates_acknowledged": summary.frame_updates_acknowledged,
            "removal_barrier_observed": summary.removal_barrier_observed,
        })
        .to_string(),
    )
    .expect("write fixture outcome");
    exit(status);
}
