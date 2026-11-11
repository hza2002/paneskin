//! Explicit orphan maintenance in a user-selected cache; never used by `run`.
use paneskin_runtime::assets::store::CacheStore;
use std::{error::Error, path::PathBuf, process::ExitCode};

fn main() -> Result<ExitCode, Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--cache")) {
        return Err("expected --cache PATH".into());
    }
    let root = PathBuf::from(args.next().ok_or("--cache requires PATH")?);
    if args.next().is_some() {
        return Err("expected --cache PATH".into());
    }
    let report = CacheStore::open(&root)?.collect_unreferenced()?;
    serde_json::to_writer(std::io::stdout().lock(), &report)?;
    Ok(
        if report.first_failure.is_some() || !report.durability_confirmed {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        },
    )
}
