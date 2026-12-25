//! Experimental bounded PNG-blob reader, not a stable API or public theme/cache format.
//!
//! `store` safely opens content-addressed packs and owns their cache leases;
//! `worker` keeps those operations outside the caller's I/O path. The primitive
//! reader below can also accept an already-open file from a trusted owner.
//! This reader never resolves paths, acquires leases, or repairs files. It hashes
//! the exact bytes on every read, including worker-owned file ranges. PNG validation is
//! limited to the header; IDAT data and the complete PNG stream are not decoded
//! or validated. This does not protect against malicious code in the same process.

pub mod manifest;
pub mod selection;
pub mod store;
pub mod worker;

use std::fmt;
use std::fs::File;
use std::io::{self, Cursor};
use std::os::unix::fs::FileExt;

use sha2::{Digest, Sha256};

const MAX_PNG_BYTES: u64 = 4 * 1024 * 1024;
const MAX_RGBA_BYTES: u64 = 16 * 1024 * 1024;
const READ_CHUNK_BYTES: usize = 16 * 1024;
#[cfg(feature = "graphics-lab")]
const PNG_HEADER_BYTES: usize = 8 + 12 + 13; // Signature and complete IHDR including CRC.
const MAX_NAME_BYTES: usize = 64;
const SHA256_HEX_LEN: usize = 64;

/// Serde also accepts positional arrays for derived structs. Cache
/// references and selections require named fields, including at the root.
fn parse_record<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

fn valid_dimensions(width: u32, height: u32) -> bool {
    // Two u32 dimensions fit in u64. Compare pixels before multiplying by four.
    width != 0 && height != 0 && u64::from(width) * u64::from(height) <= MAX_RGBA_BYTES / 4
}

fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= MAX_NAME_BYTES
        && bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

fn lowercase_digest(value: &str) -> bool {
    value.len() == SHA256_HEX_LEN
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSpec {
    pub offset: u64,
    pub length: u64,
    pub sha256: [u8; 32],
    pub width: u32,
    pub height: u32,
}

#[derive(Debug)]
pub enum AssetError {
    Io(io::Error),
    NotRegular,
    PackLength,
    FrameBounds,
    Budget,
    HashMismatch,
    PngHeader(png::DecodingError),
    Dimensions,
    FrameNotIndexed,
    PngProfile,
    PackHashMismatch,
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cache pack I/O failed: {error}"),
            Self::NotRegular => f.write_str("cache pack is not a regular file"),
            Self::PackLength => f.write_str("cache pack length differs from its index"),
            Self::FrameBounds => f.write_str("frame range is outside the cache pack"),
            Self::Budget => f.write_str("frame exceeds the PNG or source-pixel budget"),
            Self::HashMismatch => f.write_str("frame SHA-256 does not match its index"),
            Self::PngHeader(error) => write!(f, "invalid PNG header: {error}"),
            Self::Dimensions => f.write_str("PNG dimensions differ from the frame index"),
            Self::FrameNotIndexed => {
                f.write_str("frame is not present in the validated asset index")
            }
            Self::PngProfile => f.write_str("PNG does not use the required RGBA8 profile"),
            Self::PackHashMismatch => f.write_str("cache pack SHA-256 does not match its index"),
        }
    }
}

impl std::error::Error for AssetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::PngHeader(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for AssetError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Owned, hash-checked bytes with a valid PNG header and admitted dimensions.
/// This name does not imply that the compressed pixel stream has been decoded.
pub struct VerifiedPng {
    bytes: Vec<u8>,
    width: u32,
    height: u32,
}

#[cfg(feature = "graphics-lab")]
struct VerifiedRange {
    spec: FrameSpec,
    header: [u8; PNG_HEADER_BYTES],
}

impl VerifiedPng {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

pub struct PackReader {
    file: File,
    expected_length: u64,
}

impl PackReader {
    pub fn new(file: File, expected_length: u64) -> Result<Self, AssetError> {
        let reader = Self {
            file,
            expected_length,
        };
        reader.check_file()?;
        Ok(reader)
    }

    fn check_file(&self) -> Result<(), AssetError> {
        let metadata = self.file.metadata()?;
        if !metadata.is_file() {
            return Err(AssetError::NotRegular);
        }
        if metadata.len() != self.expected_length {
            return Err(AssetError::PackLength);
        }
        Ok(())
    }

    /// Explicit full-pack check, never called during ordinary frame admission.
    pub fn verify_pack(&self, expected: [u8; 32]) -> Result<(), AssetError> {
        self.check_file()?;
        let mut digest = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        let mut offset = 0;
        while offset < self.expected_length {
            let length = (self.expected_length - offset).min(buffer.len() as u64) as usize;
            self.file.read_exact_at(&mut buffer[..length], offset)?;
            digest.update(&buffer[..length]);
            offset += length as u64;
        }
        self.check_file()?;
        if <[u8; 32]>::from(digest.finalize()) != expected {
            return Err(AssetError::PackHashMismatch);
        }
        Ok(())
    }

    pub fn read_frame(&self, spec: FrameSpec) -> Result<VerifiedPng, AssetError> {
        let mut bytes = Vec::new();
        self.read_frame_bytes(spec, &mut bytes)?;
        Self::check_frame(spec, &bytes)?;
        Ok(VerifiedPng {
            bytes,
            width: spec.width,
            height: spec.height,
        })
    }

    fn admit_frame(&self, spec: FrameSpec) -> Result<usize, AssetError> {
        // All admission checks precede allocation and reading.
        let end = spec
            .offset
            .checked_add(spec.length)
            .ok_or(AssetError::FrameBounds)?;
        if spec.length == 0 || end > self.expected_length {
            return Err(AssetError::FrameBounds);
        }
        if spec.length > MAX_PNG_BYTES || !valid_dimensions(spec.width, spec.height) {
            return Err(AssetError::Budget);
        }
        self.check_file()?;
        usize::try_from(spec.length).map_err(|_| AssetError::Budget)
    }

    fn read_frame_bytes(&self, spec: FrameSpec, bytes: &mut Vec<u8>) -> Result<(), AssetError> {
        let length = self.admit_frame(spec)?;
        bytes.clear();
        bytes.try_reserve_exact(length).map_err(io::Error::other)?;
        bytes.resize(length, 0);
        self.file.read_exact_at(bytes, spec.offset)?;
        self.check_file()
    }

    fn check_frame(spec: FrameSpec, bytes: &[u8]) -> Result<(), AssetError> {
        Self::check_png(spec, Sha256::digest(bytes).into(), bytes)
    }

    /// Only for a pinned private snapshot. Hash the entire range and retain
    /// IHDR from the same read, without mapping a potentially truncated file.
    #[cfg(feature = "graphics-lab")]
    fn verify_range(&self, spec: FrameSpec) -> Result<VerifiedRange, AssetError> {
        let length = self.admit_frame(spec)?;
        let mut digest = Sha256::new();
        let mut buffer = [0; READ_CHUNK_BYTES];
        let mut header = [0; PNG_HEADER_BYTES];
        for start in (0..length).step_by(buffer.len()) {
            let count = (length - start).min(buffer.len());
            let chunk = &mut buffer[..count];
            self.file.read_exact_at(chunk, spec.offset + start as u64)?;
            digest.update(&*chunk);
            if start == 0 {
                let n = count.min(header.len());
                header[..n].copy_from_slice(&chunk[..n]);
            }
        }
        self.check_file()?;
        Self::check_png(
            spec,
            digest.finalize().into(),
            &header[..length.min(PNG_HEADER_BYTES)],
        )?;
        Ok(VerifiedRange { spec, header })
    }

    fn check_png(spec: FrameSpec, actual: [u8; 32], bytes: &[u8]) -> Result<(), AssetError> {
        if actual != spec.sha256 {
            return Err(AssetError::HashMismatch);
        }
        // read_header_info stops at IHDR; never allocate a decoded output frame.
        let mut decoder =
            png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: 64 * 1024 });
        decoder.ignore_checksums(false);
        let info = decoder.read_header_info().map_err(AssetError::PngHeader)?;
        if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
            return Err(AssetError::PngProfile);
        }
        if (info.width, info.height) != (spec.width, spec.height) {
            return Err(AssetError::Dimensions);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TestPack {
        file: File,
        path: PathBuf,
    }
    impl TestPack {
        fn new(bytes: &[u8]) -> Self {
            let path = std::env::temp_dir().join(format!(
                "paneskin-blob-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            file.write_all_at(bytes, 0).unwrap();
            Self { file, path }
        }
        fn reader(&self) -> PackReader {
            PackReader::new(
                self.file.try_clone().unwrap(),
                self.file.metadata().unwrap().len(),
            )
            .unwrap()
        }
    }
    impl Drop for TestPack {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&vec![128; width as usize * height as usize * 4])
                .unwrap();
        }
        out
    }
    fn spec(bytes: &[u8], offset: u64, width: u32, height: u32) -> FrameSpec {
        FrameSpec {
            offset,
            length: bytes.len() as u64,
            sha256: Sha256::digest(bytes).into(),
            width,
            height,
        }
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn python_fixture_blobs_reach_graphics_without_pixel_decode() {
        use crate::graphics::{
            Encoder, HeaderCheckedPng, Image, ImageId, ImageKind, PlacementId, Transport,
        };

        let index: serde_json::Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/cache/index.json")).unwrap();
        let bytes = include_bytes!("../../../tests/fixtures/cache/frames.bin");
        assert_eq!(index["fixture_format"], 1);
        assert!(!bytes.is_empty());
        let blobs = index["blobs"].as_array().unwrap();
        assert_eq!(blobs.len(), 2);
        let originals: [&[u8]; 2] = [
            include_bytes!("../../../tests/fixtures/graphics/red.png"),
            include_bytes!("../../../tests/fixtures/graphics/green.png"),
        ];
        let pack = TestPack::new(bytes);
        let reader = PackReader::new(
            pack.file.try_clone().unwrap(),
            index["pack_bytes"].as_u64().unwrap(),
        )
        .unwrap();
        let parse_hash = |value: &serde_json::Value| -> [u8; 32] {
            let text = value.as_str().unwrap();
            std::array::from_fn(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap())
        };
        assert_eq!(
            <[u8; 32]>::from(Sha256::digest(bytes)),
            parse_hash(&index["pack_sha256"])
        );
        for (blob, original) in blobs.iter().zip(originals) {
            let spec = FrameSpec {
                offset: blob["offset"].as_u64().unwrap(),
                length: blob["length"].as_u64().unwrap(),
                sha256: parse_hash(&blob["sha256"]),
                width: u32::try_from(blob["width"].as_u64().unwrap()).unwrap(),
                height: u32::try_from(blob["height"].as_u64().unwrap()).unwrap(),
            };
            let verified = reader.read_frame(spec).unwrap();
            assert_eq!(verified.bytes(), original);
            let header = HeaderCheckedPng::new(verified.bytes()).unwrap();
            let mut image = Image::new(
                ImageId::new(1).unwrap(),
                PlacementId::new(1).unwrap(),
                header.size(),
                ImageKind::Animated,
            );
            let encoder = Encoder::new(Transport::Direct, 16 * 1024).unwrap();
            assert!(
                !image
                    .stage_initial(&encoder, header)
                    .unwrap()
                    .transaction()
                    .bytes()
                    .is_empty()
            );
        }
    }

    #[test]
    fn reads_exact_blobs_without_shared_seek_and_owns_verified_bytes() {
        let first = png(1, 1);
        let second = png(2, 1);
        let pack = TestPack::new(&[first.as_slice(), second.as_slice()].concat());
        let reader = pack.reader();
        let result = reader
            .read_frame(spec(&second, first.len() as u64, 2, 1))
            .unwrap();
        assert_eq!(result.bytes(), second);
        assert_eq!(result.dimensions(), (2, 1));
        assert_eq!(
            reader.read_frame(spec(&first, 0, 1, 1)).unwrap().bytes(),
            first
        );
        pack.file.write_all_at(&[0], first.len() as u64).unwrap();
        assert_eq!(result.bytes(), second); // no later reread from a mutable file
        assert!(matches!(
            reader.read_frame(spec(&second, first.len() as u64, 2, 1)),
            Err(AssetError::HashMismatch)
        ));
        assert!(reader.read_frame(spec(&first, 0, 1, 1)).is_ok());
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn snapshot_verifies_the_exact_range_including_the_last_partial_chunk() {
        let mut bytes = png(16, 16);
        // The runtime checks IHDR and the entire indexed digest, without
        // decoding IDAT. Pad the test read across two chunk boundaries.
        bytes.resize(2 * READ_CHUNK_BYTES + 1, 7);
        let frame = spec(&bytes, 5, 16, 16);
        let pack = TestPack::new(&[b"start", bytes.as_slice(), b"end"].concat());
        let reader = pack.reader();
        let range = reader.verify_range(frame).unwrap();
        assert_eq!(range.spec, frame);
        assert_eq!(range.header, bytes[..PNG_HEADER_BYTES]);
        assert!(matches!(
            reader.verify_range(FrameSpec { height: 1, ..frame }),
            Err(AssetError::Dimensions)
        ));
        pack.file
            .write_all_at(&[0], frame.offset + frame.length - 1)
            .unwrap();
        assert!(matches!(
            reader.verify_range(frame),
            Err(AssetError::HashMismatch)
        ));
        bytes[29] ^= 1;
        pack.file.write_all_at(&bytes, frame.offset).unwrap();
        assert!(matches!(
            reader.verify_range(spec(&bytes, frame.offset, 16, 16)),
            Err(AssetError::PngHeader(_))
        ));
        pack.file.set_len(frame.length).unwrap();
        assert!(matches!(
            reader.verify_range(frame),
            Err(AssetError::PackLength)
        ));
    }

    #[test]
    fn rejects_range_overflow_and_budgets_before_reading() {
        let frame = png(1, 1);
        let pack = TestPack::new(&frame);
        let reader = pack.reader();
        let original = spec(&frame, 0, 1, 1);
        for candidate in [
            FrameSpec {
                offset: u64::MAX,
                ..original
            },
            FrameSpec {
                length: 0,
                ..original
            },
            FrameSpec {
                offset: 1,
                ..original
            },
        ] {
            assert!(matches!(
                reader.read_frame(candidate),
                Err(AssetError::FrameBounds)
            ));
        }
        for candidate in [
            FrameSpec {
                width: 0,
                ..original
            },
            FrameSpec {
                width: u32::MAX,
                height: u32::MAX,
                ..original
            },
            FrameSpec {
                width: 2049,
                height: 2048,
                ..original
            },
        ] {
            assert!(matches!(
                reader.read_frame(candidate),
                Err(AssetError::Budget)
            ));
        }
        let oversized = TestPack::new(&vec![0; MAX_PNG_BYTES as usize + 1]);
        assert!(matches!(
            oversized.reader().read_frame(FrameSpec {
                length: MAX_PNG_BYTES + 1,
                ..original
            }),
            Err(AssetError::Budget)
        ));
    }

    #[test]
    fn rejects_wrong_dimensions_and_bad_ihdr_even_with_matching_hash() {
        let frame = png(1, 1);
        let pack = TestPack::new(&frame);
        assert!(matches!(
            pack.reader().read_frame(spec(&frame, 0, 2, 1)),
            Err(AssetError::Dimensions)
        ));
        let mut bad_crc = frame.clone();
        bad_crc[29] ^= 1; // IHDR CRC
        let bad = TestPack::new(&bad_crc);
        assert!(matches!(
            bad.reader().read_frame(spec(&bad_crc, 0, 1, 1)),
            Err(AssetError::PngHeader(_))
        ));
        let truncated = &frame[..20];
        let short = TestPack::new(truncated);
        assert!(matches!(
            short.reader().read_frame(spec(truncated, 0, 1, 1)),
            Err(AssetError::PngHeader(_))
        ));
    }

    #[test]
    fn rejects_nonregular_wrong_length_and_truncation_after_open() {
        assert!(matches!(
            PackReader::new(File::open(std::env::temp_dir()).unwrap(), 0),
            Err(AssetError::NotRegular)
        ));
        let frame = png(1, 1);
        let pack = TestPack::new(&frame);
        assert!(matches!(
            PackReader::new(pack.file.try_clone().unwrap(), 0),
            Err(AssetError::PackLength)
        ));
        let reader = pack.reader();
        pack.file.set_len(frame.len() as u64 - 1).unwrap();
        assert!(matches!(
            reader.read_frame(spec(&frame, 0, 1, 1)),
            Err(AssetError::PackLength)
        ));
    }
    #[test]
    fn explicit_pack_hash_check_detects_changes_and_profile_rejects_grayscale() {
        let frame = png(1, 1);
        let pack = TestPack::new(&frame);
        let reader = pack.reader();
        let expected = Sha256::digest(&frame).into();
        reader.verify_pack(expected).unwrap();
        pack.file.write_all_at(&[0], 0).unwrap();
        assert!(matches!(
            reader.verify_pack(expected),
            Err(AssetError::PackHashMismatch)
        ));
        let mut gray = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut gray, 1, 1);
            encoder.set_color(png::ColorType::Grayscale);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[128])
                .unwrap();
        }
        let pack = TestPack::new(&gray);
        assert!(matches!(
            pack.reader().read_frame(spec(&gray, 0, 1, 1)),
            Err(AssetError::PngProfile)
        ));
    }
}
