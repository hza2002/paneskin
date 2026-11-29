use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, env, fs, io::Read, path::Path};

fn field(digest: &mut Sha256, name: &str, data: &[u8]) {
    for bytes in [name.as_bytes(), data] {
        digest.update((bytes.len() as u64).to_be_bytes());
        digest.update(bytes);
    }
}

fn source_bytes(path: &Path) -> Vec<u8> {
    println!("cargo:rerun-if-changed={}", path.display());
    let mut bytes = Vec::new();
    fs::File::open(path)
        .unwrap_or_else(|error| panic!("missing bundled source {}: {error}", path.display()))
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .expect("read bundled build source");
    assert!(bytes.len() <= 8 * 1024 * 1024, "oversized bundled source");
    bytes
}

fn source_stamp(root: &Path, theme: &str) -> String {
    let list = source_bytes(&root.join(format!("paneskin_prebuild_data/{theme}-inputs.txt")));
    assert!(
        list.len() <= 4096 && list.ends_with(b"\n") && !list.contains(&b'\r'),
        "invalid bundled source list"
    );
    let mut digest = Sha256::new();
    field(&mut digest, "format", b"paneskin-builtin-source-v1");
    field(&mut digest, "source-list", &list);
    let mut seen = BTreeSet::new();
    for name in std::str::from_utf8(&list)
        .expect("UTF-8 source list")
        .lines()
    {
        assert!(
            !name.is_empty()
                && name.split('/').all(|part| {
                    !matches!(part, "" | "." | "..")
                        && part.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')
                        })
                })
                && seen.insert(name)
                && seen.len() <= 64,
            "invalid or duplicate bundled source path"
        );
        field(&mut digest, "path", name.as_bytes());
        field(&mut digest, "content", &source_bytes(&root.join(name)));
    }
    assert!(!seen.is_empty(), "empty bundled source list");
    format!("{:x}", digest.finalize())
}

fn main() {
    // Only the digest enters the binary. Runtime never needs the Python sources.
    let manifest = env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory");
    let root = Path::new(&manifest).join("../../tools/prebuild");
    let stamp = source_stamp(&root, "huawei");
    println!("cargo:rustc-env=PANESKIN_HUAWEI_SOURCE_STAMP={stamp}");
}
