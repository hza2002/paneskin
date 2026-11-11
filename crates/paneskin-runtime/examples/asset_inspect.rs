//! Explicit developer check: hashes/index/PNG headers, never pixel decoding.
use paneskin_runtime::assets::store::{ArtifactId, CacheStore};
use std::{error::Error, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut cache = None;
    let mut artifact = None;
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .ok_or("expected --cache PATH --artifact SHA256")?;
        if flag == "--cache" && cache.is_none() {
            cache = Some(PathBuf::from(value));
        } else if flag == "--artifact" && artifact.is_none() {
            artifact = Some(ArtifactId::parse(
                value.to_str().ok_or("artifact ID must be ASCII")?,
            )?);
        } else {
            return Err("expected --cache PATH --artifact SHA256".into());
        }
    }
    let store = CacheStore::open(&cache.ok_or("--cache is required")?)?;
    let artifact = artifact.ok_or("--artifact is required")?;
    let pack = store.open_artifact(&artifact)?;
    pack.verify_all()?;
    let index = pack.manifest();
    serde_json::to_writer(
        std::io::stdout().lock(),
        &serde_json::json!({
            "artifact_id": artifact.as_str(), "pack_bytes": index.pack_bytes(),
            "blobs": index.raw().blobs.len(), "clips": index.raw().clips.len(),
            "checked": "hashes-index-and-png-headers", "pixel_decode": false
        }),
    )?;
    Ok(())
}
