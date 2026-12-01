use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, env, fs, io::Read, path::Path};

fn field_header(digest: &mut Sha256, name: &str, length: u64) {
    digest.update((name.len() as u64).to_be_bytes());
    digest.update(name.as_bytes());
    digest.update(length.to_be_bytes());
}

fn field(digest: &mut Sha256, name: &str, data: &[u8]) {
    field_header(digest, name, data.len() as u64);
    digest.update(data);
}

fn open_source(path: &Path) -> fs::File {
    println!("cargo:rerun-if-changed={}", path.display());
    fs::File::open(path)
        .unwrap_or_else(|error| panic!("missing bundled source {}: {error}", path.display()))
}

fn hash_content(digest: &mut Sha256, path: &Path) {
    let file = open_source(path);
    let metadata = file.metadata().expect("stat bundled build source");
    let length = metadata.len();
    assert!(
        metadata.is_file() && (1..=128 * 1024 * 1024).contains(&length),
        "invalid bundled source {}",
        path.display()
    );
    field_header(digest, "content", length);
    let count =
        std::io::copy(&mut file.take(length + 1), digest).expect("hash bundled build source");
    assert_eq!(count, length, "bundled source length changed");
}

fn source_stamp(root: &Path, theme: &str) -> String {
    let mut list = Vec::new();
    open_source(&root.join(format!("paneskin_prebuild_data/{theme}-inputs.txt")))
        .take(4097)
        .read_to_end(&mut list)
        .expect("read bundled source list");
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
        hash_content(&mut digest, &root.join(name));
    }
    assert!(!seen.is_empty(), "empty bundled source list");
    format!("{:x}", digest.finalize())
}

fn main() {
    // Only the digest enters the binary. Runtime never needs the Python sources.
    let manifest = env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory");
    let root = Path::new(&manifest).join("../../tools/prebuild");
    for theme in ["huawei", "deepseek"] {
        let stamp = source_stamp(&root, theme);
        println!(
            "cargo:rustc-env=PANESKIN_{}_SOURCE_STAMP={stamp}",
            theme.to_ascii_uppercase()
        );
    }
}
