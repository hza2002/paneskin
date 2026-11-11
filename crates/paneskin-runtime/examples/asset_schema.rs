//! Export/check the generated experimental asset index schema; no terminal I/O.
use std::{error::Error, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let mode = args
        .next()
        .ok_or("usage: asset_schema --output|--check PATH")?;
    let path = PathBuf::from(args.next().ok_or("schema path is required")?);
    if args.next().is_some() || (mode != "--output" && mode != "--check") {
        return Err("usage: asset_schema --output|--check PATH".into());
    }
    let mut bytes = serde_json::to_vec_pretty(&paneskin_runtime::assets::manifest::schema())?;
    bytes.push(b'\n');
    if mode == "--check" {
        if std::fs::read(path)? != bytes {
            return Err("committed asset schema differs from Rust definitions".into());
        }
    } else {
        std::fs::write(path, bytes)?;
    }
    Ok(())
}
