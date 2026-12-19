//! Experimental generated asset index 0.1, not an author-facing theme format.
//!
//! Parsing establishes structural and cross-field invariants. It does not open
//! files, authenticate the manifest identity, validate PNG bytes, or interpret
//! bindings/layouts. Store and frame verification remain separate boundaries.
//! Retained collections and strings have independent deserialization limits.
//! A Serde preflight counts global timeline/reference totals without retaining
//! arrays, before typed collections are built. Escaped JSON strings may still use parser scratch
//! space up to the bounded input size; this is not an exact allocator/RSS limit.

use std::fmt;

use schemars::{JsonSchema, Schema};
use serde::de::{self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::marker::PhantomData;

use super::FrameSpec;

const MANIFEST_LIMIT: usize = 8 * 1024 * 1024;
const SAMPLE_LIMIT: usize = 100_000;
const PACK_LIMIT: u64 = 1024 * 1024 * 1024;
// File transfer admission by length requires every validated offset to fit.
#[cfg(feature = "indexed-raster-fit")]
const _: () = assert!(PACK_LIMIT <= u32::MAX as u64);
const PNG_LIMIT: u64 = 4 * 1024 * 1024;
const RGBA_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Debug)]
pub enum ManifestError {
    Length,
    Json(serde_json::Error),
    Invalid(&'static str),
}
impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length => f.write_str("asset manifest is empty or exceeds 8 MiB"),
            Self::Json(error) => write!(f, "asset manifest JSON is invalid: {error}"),
            Self::Invalid(reason) => write!(f, "asset manifest is invalid: {reason}"),
        }
    }
}
impl std::error::Error for ManifestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    PaneskinAssets,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub enum PngProfile {
    #[serde(rename = "rgba8")]
    Rgba8,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Version {
    #[schemars(range(min = 0, max = 0))]
    pub major: u32,
    #[schemars(range(min = 1, max = 1))]
    pub minor: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Builder {
    #[schemars(regex(pattern = r"^[a-z][a-z0-9_-]{0,63}$"))]
    #[serde(deserialize_with = "string64")]
    pub name: String,
    #[schemars(length(min = 1, max = 128))]
    #[schemars(regex(pattern = r"^[\x00-\x7f]+$"))]
    #[serde(deserialize_with = "string128")]
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pack {
    #[schemars(range(min = 1, max = 1073741824))]
    pub bytes: u64,
    #[schemars(regex(pattern = r"^[0-9a-f]{64}$"))]
    #[serde(deserialize_with = "string64")]
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Blob {
    pub offset: u64,
    #[schemars(range(min = 1, max = 4194304))]
    pub length: u64,
    #[schemars(regex(pattern = r"^[0-9a-f]{64}$"))]
    #[serde(deserialize_with = "string64")]
    pub sha256: String,
    #[schemars(range(min = 1))]
    pub width: u32,
    #[schemars(range(min = 1))]
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    #[schemars(range(min = 1))]
    pub num: u32,
    #[schemars(range(min = 1))]
    pub den: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Variant {
    #[schemars(regex(pattern = r"^[a-z][a-z0-9_-]{0,63}$"))]
    #[serde(deserialize_with = "string64")]
    pub id: String,
    #[schemars(range(min = 1))]
    pub width: u32,
    #[schemars(range(min = 1))]
    pub height: u32,
    #[schemars(length(min = 1, max = 100000))]
    #[serde(deserialize_with = "frame_indices")]
    pub frame_blob_indices: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    #[schemars(regex(pattern = r"^[a-z][a-z0-9_-]{0,63}$"))]
    #[serde(deserialize_with = "string64")]
    pub id: String,
    pub native_fps: Rate,
    #[schemars(length(min = 1, max = 100000))]
    #[serde(deserialize_with = "durations")]
    pub durations_us: Vec<u64>,
    #[schemars(length(min = 1, max = 32))]
    #[serde(deserialize_with = "variants")]
    pub variants: Vec<Variant>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: Format,
    pub version: Version,
    #[schemars(length(max = 0))]
    #[serde(deserialize_with = "features")]
    pub required_features: Vec<String>,
    pub png_profile: PngProfile,
    #[schemars(regex(pattern = r"^[0-9a-f]{64}$"))]
    #[serde(deserialize_with = "string64")]
    pub build_key: String,
    pub builder: Builder,
    pub pack: Pack,
    #[schemars(length(min = 1, max = 100000))]
    #[serde(deserialize_with = "blobs")]
    pub blobs: Vec<Blob>,
    #[schemars(length(min = 1, max = 256))]
    #[serde(deserialize_with = "clips")]
    pub clips: Vec<Clip>,
}

// Two blob indices per variant (at most 256 clips × 32 variants).
#[cfg(feature = "indexed-raster-fit")]
type ClipExtremes = Box<[[u32; 2]]>;

/// Validated immutable metadata. Raw deserialization alone is not admission.
#[derive(Debug)]
pub struct ValidatedManifest {
    inner: Manifest,
    blob_order: Vec<usize>,
    #[cfg(feature = "indexed-raster-fit")]
    length_extremes: Box<[ClipExtremes]>,
}

/// A raster and its timeline from the same immutable manifest.
#[cfg(feature = "graphics-lab")]
pub(crate) struct Raster<'a> {
    #[cfg(feature = "raster-spans")]
    pub key: RasterKey,
    pub clip: &'a Clip,
    pub variant: &'a Variant,
    /// Blob indices sufficient to test a contiguous interval of allowed lengths.
    pub length_samples: &'a [u32],
}

/// Relative to the immutable manifest that supplied the raster.
#[cfg(feature = "raster-spans")]
#[derive(Clone, Copy)]
pub(crate) struct RasterKey {
    clip: usize,
    variant: usize,
}

impl ValidatedManifest {
    #[cfg(feature = "raster-spans")]
    pub(crate) fn blob_index(&self, key: RasterKey, sample: usize) -> Option<u32> {
        self.inner
            .clips
            .get(key.clip)?
            .variants
            .get(key.variant)?
            .frame_blob_indices
            .get(sample)
            .copied()
    }

    pub fn pack_hash(&self) -> [u8; 32] {
        hash(&self.inner.pack.sha256).expect("validated pack digest")
    }
    pub fn pack_bytes(&self) -> u64 {
        self.inner.pack.bytes
    }
    pub fn frame(&self, index: u32) -> Option<FrameSpec> {
        let blob = self.inner.blobs.get(index as usize)?;
        Some(FrameSpec {
            offset: blob.offset,
            length: blob.length,
            sha256: hash(&blob.sha256)?,
            width: blob.width,
            height: blob.height,
        })
    }
    pub fn clip(&self, id: &str) -> Option<&Clip> {
        self.inner.clips.iter().find(|clip| clip.id == id)
    }
    #[cfg(feature = "graphics-lab")]
    pub(crate) fn raster(&self, id: &str, tier: &str) -> Option<Raster<'_>> {
        let clips = &self.inner.clips;
        let i = clips.iter().position(|c| c.id == id)?;
        let clip = &clips[i];
        let j = clip.variants.iter().position(|v| v.id == tier)?;
        let variant = &clip.variants[j];
        Some(Raster {
            #[cfg(feature = "raster-spans")]
            key: RasterKey {
                clip: i,
                variant: j,
            },
            clip,
            variant,
            #[cfg(feature = "indexed-raster-fit")]
            length_samples: &self.length_extremes[i][j],
            #[cfg(not(feature = "indexed-raster-fit"))]
            length_samples: &variant.frame_blob_indices,
        })
    }

    /// Checks an exact descriptor against the admitted index, without scanning
    /// all blobs. An offset match alone does not authorize different bytes.
    pub fn contains_frame(&self, frame: &FrameSpec) -> bool {
        let Ok(position) = self
            .blob_order
            .binary_search_by_key(&frame.offset, |index| self.inner.blobs[*index].offset)
        else {
            return false;
        };
        self.frame(self.blob_order[position] as u32).as_ref() == Some(frame)
    }
    pub fn raw(&self) -> &Manifest {
        &self.inner
    }
}

pub fn schema() -> Schema {
    schemars::schema_for!(Manifest)
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<ValidatedManifest, ManifestError> {
        if bytes.is_empty() || bytes.len() > MANIFEST_LIMIT {
            return Err(ManifestError::Length);
        }
        // First pass retains no collections: global totals are checked before
        // the typed pass allocates any per-clip timeline/reference vectors.
        let mut deserializer = serde_json::Deserializer::from_slice(bytes);
        let mut counts = Counts::default();
        CountSeed {
            kind: CountKind::Root,
            counts: &mut counts,
        }
        .deserialize(&mut deserializer)
        .map_err(ManifestError::Json)?;
        deserializer.end().map_err(ManifestError::Json)?;
        let manifest: Self = serde_json::from_slice(bytes).map_err(ManifestError::Json)?;
        let blob_order = manifest.validate()?;
        Ok(ValidatedManifest {
            #[cfg(feature = "indexed-raster-fit")]
            length_extremes: manifest
                .clips
                .iter()
                .map(|clip| {
                    clip.variants
                        .iter()
                        .map(|variant| {
                            // Only after validation proves nonempty, in-range references.
                            let indices = &variant.frame_blob_indices;
                            let length = |index: &&u32| manifest.blobs[**index as usize].length;
                            [
                                *indices.iter().min_by_key(length).unwrap(),
                                *indices.iter().max_by_key(length).unwrap(),
                            ]
                        })
                        .collect()
                })
                .collect(),
            inner: manifest,
            blob_order,
        })
    }

    fn validate(&self) -> Result<Vec<usize>, ManifestError> {
        let invalid = ManifestError::Invalid;
        if self.version.major != 0 || self.version.minor != 1 {
            return Err(invalid("unsupported index version"));
        }
        if !self.required_features.is_empty() {
            return Err(invalid("unsupported required features"));
        }
        if hash(&self.build_key).is_none() || hash(&self.pack.sha256).is_none() {
            return Err(invalid("invalid build or pack digest"));
        }
        if !id(&self.builder.name)
            || self.builder.version.is_empty()
            || self.builder.version.len() > 128
            || !self.builder.version.is_ascii()
        {
            return Err(invalid("invalid builder identity"));
        }
        if self.pack.bytes == 0 || self.pack.bytes > PACK_LIMIT {
            return Err(invalid("pack length exceeds bounds"));
        }
        if self.blobs.is_empty() || self.blobs.len() > SAMPLE_LIMIT {
            return Err(invalid("blob count exceeds bounds"));
        }
        if self.clips.is_empty() || self.clips.len() > 256 {
            return Err(invalid("clip count exceeds bounds"));
        }
        for blob in &self.blobs {
            if blob.length == 0
                || blob.length > PNG_LIMIT
                || hash(&blob.sha256).is_none()
                || !dimensions(blob.width, blob.height)
            {
                return Err(invalid("invalid blob dimensions, length or digest"));
            }
            blob.offset
                .checked_add(blob.length)
                .ok_or(invalid("blob range overflow"))?;
        }
        let mut blob_order: Vec<usize> = (0..self.blobs.len()).collect();
        blob_order.sort_unstable_by_key(|index| self.blobs[*index].offset);
        let mut expected = 0;
        for index in &blob_order {
            let blob = &self.blobs[*index];
            if blob.offset != expected {
                return Err(invalid("blob ranges overlap or leave gaps"));
            }
            expected = blob.offset + blob.length; // checked above
        }
        if expected != self.pack.bytes {
            return Err(invalid("blob ranges do not cover pack"));
        }
        let mut clip_ids = std::collections::HashSet::new();
        let mut total_samples = 0usize;
        let mut total_references = 0usize;
        for clip in &self.clips {
            if !id(&clip.id) || !clip_ids.insert(&clip.id) {
                return Err(invalid("invalid or duplicate clip ID"));
            }
            if clip.native_fps.num == 0 || clip.native_fps.den == 0 {
                return Err(invalid("frame rate must be positive"));
            }
            if clip.durations_us.is_empty() || clip.durations_us.len() > SAMPLE_LIMIT {
                return Err(invalid("sample count exceeds bounds"));
            }
            total_samples = total_samples
                .checked_add(clip.durations_us.len())
                .ok_or(invalid("sample count overflow"))?;
            if total_samples > SAMPLE_LIMIT {
                return Err(invalid("total sample count exceeds bounds"));
            }
            let mut duration = 0u64;
            for sample in &clip.durations_us {
                if *sample == 0 {
                    return Err(invalid("sample duration must be positive"));
                }
                duration = duration
                    .checked_add(*sample)
                    .ok_or(invalid("clip duration overflow"))?;
            }
            if clip.variants.is_empty() || clip.variants.len() > 32 {
                return Err(invalid("variant count exceeds bounds"));
            }
            let mut variant_ids = std::collections::HashSet::new();
            for variant in &clip.variants {
                if !id(&variant.id)
                    || !variant_ids.insert(&variant.id)
                    || !dimensions(variant.width, variant.height)
                {
                    return Err(invalid("invalid or duplicate variant"));
                }
                if variant.frame_blob_indices.len() != clip.durations_us.len() {
                    return Err(invalid("variant sample count differs from timeline"));
                }
                total_references = total_references
                    .checked_add(variant.frame_blob_indices.len())
                    .ok_or(invalid("frame reference count overflow"))?;
                if total_references > SAMPLE_LIMIT {
                    return Err(invalid("total frame references exceed bounds"));
                }
                for index in &variant.frame_blob_indices {
                    let blob = self
                        .blobs
                        .get(*index as usize)
                        .ok_or(invalid("unknown blob index"))?;
                    if (blob.width, blob.height) != (variant.width, variant.height) {
                        return Err(invalid("variant and blob dimensions differ"));
                    }
                }
            }
        }
        Ok(blob_order)
    }
}

// Serde owns JSON syntax/recursion handling. These visitors bound retained data;
// escaped string decoding can still use scratch space up to the input limit.
fn bounded_vec<'de, D, T, const LIMIT: usize>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Bounded<T, const LIMIT: usize>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const LIMIT: usize> Visitor<'de> for Bounded<T, LIMIT> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "an array with at most {LIMIT} elements")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
            let mut values = Vec::new(); // Never trust size_hint for allocation.
            while values.len() < LIMIT {
                match sequence.next_element()? {
                    Some(value) => values.push(value),
                    None => return Ok(values),
                }
            }
            if sequence.next_element::<IgnoredAny>()?.is_some() {
                return Err(de::Error::custom("array exceeds its element limit"));
            }
            Ok(values)
        }
    }
    deserializer.deserialize_seq(Bounded::<T, LIMIT>(PhantomData))
}
macro_rules! bounded_sequence {
    ($name:ident, $item:ty, $limit:expr) => {
        fn $name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<$item>, D::Error> {
            bounded_vec::<D, $item, $limit>(deserializer)
        }
    };
}
bounded_sequence!(blobs, Blob, SAMPLE_LIMIT);
bounded_sequence!(clips, Clip, 256);
bounded_sequence!(variants, Variant, 32);
bounded_sequence!(durations, u64, SAMPLE_LIMIT);
bounded_sequence!(frame_indices, u32, SAMPLE_LIMIT);
bounded_sequence!(features, String, 0);

fn bounded_string<'de, D: Deserializer<'de>, const LIMIT: usize>(
    deserializer: D,
) -> Result<String, D::Error> {
    struct Bounded<const LIMIT: usize>;
    impl<const LIMIT: usize> Visitor<'_> for Bounded<LIMIT> {
        type Value = String;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "a string of at most {LIMIT} bytes")
        }
        fn visit_str<E: de::Error>(self, value: &str) -> Result<String, E> {
            if value.len() > LIMIT {
                return Err(E::custom("string exceeds its byte limit"));
            }
            Ok(value.to_owned())
        }
        fn visit_string<E: de::Error>(self, value: String) -> Result<String, E> {
            if value.len() > LIMIT {
                return Err(E::custom("string exceeds its byte limit"));
            }
            Ok(value)
        }
    }
    deserializer.deserialize_string(Bounded::<LIMIT>)
}
fn string64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    bounded_string::<D, 64>(deserializer)
}
fn string128<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    bounded_string::<D, 128>(deserializer)
}

#[derive(Default)]
struct Counts {
    samples: usize,
    references: usize,
}
#[derive(Clone, Copy)]
enum CountKind {
    Root,
    Clips,
    Clip,
    Variants,
    Variant,
    Samples,
    References,
}
struct CountSeed<'a> {
    kind: CountKind,
    counts: &'a mut Counts,
}
#[derive(Clone, Copy)]
enum CountKey {
    Clips,
    Durations,
    Variants,
    References,
    Other,
}
impl<'de> Deserialize<'de> for CountKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;
        impl Visitor<'_> for KeyVisitor {
            type Value = CountKey;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a field name")
            }
            fn visit_str<E: de::Error>(self, key: &str) -> Result<CountKey, E> {
                Ok(match key {
                    "clips" => CountKey::Clips,
                    "durations_us" => CountKey::Durations,
                    "variants" => CountKey::Variants,
                    "frame_blob_indices" => CountKey::References,
                    _ => CountKey::Other,
                })
            }
        }
        deserializer.deserialize_identifier(KeyVisitor)
    }
}
impl<'de> DeserializeSeed<'de> for CountSeed<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        match self.kind {
            CountKind::Root | CountKind::Clip | CountKind::Variant => {
                deserializer.deserialize_map(self)
            }
            _ => deserializer.deserialize_seq(self),
        }
    }
}
impl<'de> Visitor<'de> for CountSeed<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("asset index metadata")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<CountKey>()? {
            let kind = match (self.kind, key) {
                (CountKind::Root, CountKey::Clips) => Some(CountKind::Clips),
                (CountKind::Clip, CountKey::Durations) => Some(CountKind::Samples),
                (CountKind::Clip, CountKey::Variants) => Some(CountKind::Variants),
                (CountKind::Variant, CountKey::References) => Some(CountKind::References),
                _ => None,
            };
            if let Some(kind) = kind {
                map.next_value_seed(CountSeed {
                    kind,
                    counts: self.counts,
                })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<(), A::Error> {
        match self.kind {
            CountKind::Clips | CountKind::Variants => {
                let kind = if matches!(self.kind, CountKind::Clips) {
                    CountKind::Clip
                } else {
                    CountKind::Variant
                };
                while sequence
                    .next_element_seed(CountSeed {
                        kind,
                        counts: self.counts,
                    })?
                    .is_some()
                {}
            }
            CountKind::Samples | CountKind::References => {
                let count = if matches!(self.kind, CountKind::Samples) {
                    &mut self.counts.samples
                } else {
                    &mut self.counts.references
                };
                while sequence.next_element::<IgnoredAny>()?.is_some() {
                    if *count == SAMPLE_LIMIT {
                        return Err(de::Error::custom(
                            "global timeline/reference count exceeds limit",
                        ));
                    }
                    *count += 1;
                }
            }
            _ => unreachable!("map kinds deserialize through visit_map"),
        }
        Ok(())
    }
}

fn dimensions(width: u32, height: u32) -> bool {
    width != 0
        && height != 0
        && u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|size| size.checked_mul(4))
            .is_some_and(|size| size <= RGBA_LIMIT)
}
fn id(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase()
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_' || *byte == b'-'
        })
}
fn hash(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return None;
    }
    Some(std::array::from_fn(|i| {
        let digit = |byte: u8| {
            if byte <= b'9' {
                byte - b'0'
            } else {
                byte - b'a' + 10
            }
        };
        digit(value.as_bytes()[2 * i]) * 16 + digit(value.as_bytes()[2 * i + 1])
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    fn valid() -> Value {
        json!({"format":"paneskin-assets","version":{"major":0,"minor":1},"required_features":[],"png_profile":"rgba8","build_key":"a".repeat(64),"builder":{"name":"paneskin","version":"test-1"},"pack":{"bytes":20,"sha256":"b".repeat(64)},"blobs":[{"offset":0,"length":10,"sha256":"c".repeat(64),"width":16,"height":16},{"offset":10,"length":10,"sha256":"d".repeat(64),"width":16,"height":16}],"clips":[{"id":"intro","native_fps":{"num":60,"den":1},"durations_us":[16667,16666],"variants":[{"id":"standard","width":16,"height":16,"frame_blob_indices":[0,1]}]}]})
    }
    fn parse(value: &Value) -> Result<ValidatedManifest, ManifestError> {
        Manifest::parse(&serde_json::to_vec(value).unwrap())
    }
    #[test]
    fn valid_index_exposes_only_validated_views() {
        let parsed = parse(&valid()).unwrap();
        assert_eq!(parsed.pack_bytes(), 20);
        assert_eq!(parsed.frame(1).unwrap().offset, 10);
        assert!(parsed.contains_frame(&parsed.frame(1).unwrap()));
        assert!(!parsed.contains_frame(&FrameSpec {
            offset: 1,
            ..parsed.frame(0).unwrap()
        }));
        assert!(!parsed.contains_frame(&FrameSpec {
            sha256: [0; 32],
            ..parsed.frame(0).unwrap()
        }));
        assert!(!parsed.contains_frame(&FrameSpec {
            width: 1,
            ..parsed.frame(0).unwrap()
        }));
        assert!(parsed.frame(2).is_none());
        assert_eq!(parsed.clip("intro").unwrap().durations_us, [16667, 16666]);
        assert!(parsed.clip("missing").is_none());
        assert_eq!(parsed.raw().blobs.len(), 2);
        assert!(serde_json::to_value(schema()).unwrap()["properties"].is_object());
    }
    #[test]
    fn rejects_structure_version_features_and_identity() {
        for (pointer, replacement) in [
            ("/version/major", json!(1)),
            ("/version/minor", json!(2)),
            ("/required_features", json!(["future"])),
            ("/format", json!("other")),
            ("/png_profile", json!("rgb8")),
            ("/build_key", json!("A".repeat(64))),
            ("/builder/name", json!("../bad")),
            ("/builder/version", json!("é")),
            ("/builder/version", json!("")),
            ("/pack/bytes", json!(0)),
            ("/pack/bytes", json!(PACK_LIMIT + 1)),
        ] {
            let mut value = valid();
            *value.pointer_mut(pointer).unwrap() = replacement;
            assert!(parse(&value).is_err(), "{pointer}");
        }
        let mut value = valid();
        value["clips"][0]["unexpected"] = json!(true);
        assert!(matches!(parse(&value), Err(ManifestError::Json(_))));
        assert!(matches!(Manifest::parse(b""), Err(ManifestError::Length)));
        assert!(matches!(
            Manifest::parse(&vec![b' '; MANIFEST_LIMIT + 1]),
            Err(ManifestError::Length)
        ));
        assert!(matches!(
            Manifest::parse(b"{\"format\":\"paneskin-assets\",\"format\":\"paneskin-assets\"}"),
            Err(ManifestError::Json(_))
        ));
    }
    #[test]
    fn rejects_blob_gaps_overlaps_overflow_and_source_budgets() {
        for (pointer, replacement) in [
            ("/blobs/0/offset", json!(1)),
            ("/blobs/1/offset", json!(9)),
            ("/blobs/1/offset", json!(u64::MAX)),
            ("/blobs/0/length", json!(0)),
            ("/blobs/0/length", json!(PNG_LIMIT + 1)),
            ("/blobs/0/width", json!(0)),
            ("/blobs/0/width", json!(u32::MAX)),
            ("/blobs/0/sha256", json!("g".repeat(64))),
            ("/pack/bytes", json!(21)),
        ] {
            let mut value = valid();
            *value.pointer_mut(pointer).unwrap() = replacement;
            assert!(parse(&value).is_err(), "{pointer}");
        }
        let mut value = valid();
        value["blobs"] = json!([]);
        assert!(parse(&value).is_err());
        let mut value = valid();
        value["blobs"].as_array_mut().unwrap().swap(0, 1);
        value["clips"][0]["variants"][0]["frame_blob_indices"] = json!([1, 0]);
        assert!(parse(&value).is_ok());
        let parsed = parse(&value).unwrap();
        assert_eq!(parsed.frame(0).unwrap().offset, 10);
        assert!(parsed.contains_frame(&parsed.frame(0).unwrap()));
        assert!(parsed.contains_frame(&parsed.frame(1).unwrap()));
    }
    #[test]
    fn rejects_timeline_variant_and_reference_inconsistency() {
        for (pointer, replacement) in [
            ("/clips/0/native_fps/den", json!(0)),
            ("/clips/0/durations_us", json!([u64::MAX, 1])),
            ("/clips/0/durations_us", json!([0, 1])),
            ("/clips/0/durations_us", json!([])),
            ("/clips/0/variants", json!([])),
            ("/clips/0/variants/0/width", json!(17)),
            ("/clips/0/variants/0/frame_blob_indices", json!([0])),
            ("/clips/0/variants/0/frame_blob_indices", json!([0, 2])),
        ] {
            let mut value = valid();
            *value.pointer_mut(pointer).unwrap() = replacement;
            assert!(parse(&value).is_err(), "{pointer}");
        }
        let mut value = valid();
        let duplicate = value["clips"][0].clone();
        value["clips"].as_array_mut().unwrap().push(duplicate);
        assert!(parse(&value).is_err());
        let mut value = valid();
        let duplicate = value["clips"][0]["variants"][0].clone();
        value["clips"][0]["variants"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(parse(&value).is_err());
    }
    #[test]
    fn rejects_global_counts_even_when_each_clip_is_within_bounds() {
        let mut value = valid();
        value["clips"][0]["durations_us"] = json!(vec![1u64; 50_001]);
        value["clips"][0]["variants"][0]["frame_blob_indices"] = json!(vec![0u32; 50_001]);
        let mut second = value["clips"][0].clone();
        second["id"] = json!("idle");
        value["clips"].as_array_mut().unwrap().push(second);
        assert!(parse(&value).is_err());
        let mut value = valid();
        value["clips"][0]["durations_us"] = json!(vec![1u64; 50_001]);
        value["clips"][0]["variants"][0]["frame_blob_indices"] = json!(vec![0u32; 50_001]);
        let mut second = value["clips"][0]["variants"][0].clone();
        second["id"] = json!("high");
        value["clips"][0]["variants"]
            .as_array_mut()
            .unwrap()
            .push(second);
        assert!(parse(&value).is_err());
    }

    #[test]
    fn semantic_count_limits_cover_all_index_collections() {
        let original: Manifest = serde_json::from_value(valid()).unwrap();
        let mut candidate = original.clone();
        candidate.blobs = vec![original.blobs[0].clone(); SAMPLE_LIMIT + 1];
        assert!(matches!(
            candidate.validate(),
            Err(ManifestError::Invalid("blob count exceeds bounds"))
        ));
        let mut candidate = original.clone();
        candidate.clips = vec![original.clips[0].clone(); 257];
        assert!(matches!(
            candidate.validate(),
            Err(ManifestError::Invalid("clip count exceeds bounds"))
        ));
        let mut candidate = original.clone();
        candidate.clips[0].variants = vec![original.clips[0].variants[0].clone(); 33];
        assert!(matches!(
            candidate.validate(),
            Err(ManifestError::Invalid("variant count exceeds bounds"))
        ));
        let mut candidate = original;
        candidate.clips[0].durations_us = vec![1; SAMPLE_LIMIT + 1];
        assert!(matches!(
            candidate.validate(),
            Err(ManifestError::Invalid("sample count exceeds bounds"))
        ));
    }

    #[test]
    fn shared_python_rust_cases_have_identical_admission() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../../../tests/fixtures/assets/cases.json"))
                .unwrap();
        assert_eq!(cases.len(), 21);
        for case in cases {
            assert_eq!(
                Manifest::parse(&serde_json::to_vec(&case["manifest"]).unwrap()).is_ok(),
                case["valid"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
        }
        let valid = Manifest::parse(include_bytes!(
            "../../../../tests/fixtures/assets/valid.json"
        ))
        .unwrap();
        assert_eq!(valid.raw().blobs.len(), 2);
        assert!(valid.contains_frame(&valid.frame(0).unwrap()));
    }

    #[test]
    fn bounded_sequence_stops_typed_deserialization_at_its_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static DECODED: AtomicUsize = AtomicUsize::new(0);
        struct Counted;
        impl<'de> Deserialize<'de> for Counted {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                u8::deserialize(deserializer)?;
                DECODED.fetch_add(1, Ordering::Relaxed);
                Ok(Self)
            }
        }
        let mut deserializer = serde_json::Deserializer::from_str("[1,2,3,4,5]");
        assert!(bounded_vec::<_, Counted, 2>(&mut deserializer).is_err());
        assert_eq!(DECODED.load(Ordering::Relaxed), 2);
        let mut deserializer = serde_json::Deserializer::from_str("[\"not retained\"]");
        assert!(features(&mut deserializer).is_err());
        let mut deserializer = serde_json::Deserializer::from_str("[]");
        assert!(features(&mut deserializer).unwrap().is_empty());
    }

    #[test]
    fn global_limits_reject_raw_json_before_the_typed_pass() {
        // This valid JSON is far below 8 MiB, but exceeds a timeline's typed
        // allocation limit. Even incomplete metadata is stopped by preflight.
        let input = format!(
            "{{\"clips\":[{{\"durations_us\":[{}]}}]}}",
            vec!["1"; SAMPLE_LIMIT + 1].join(",")
        );
        assert!(input.len() < MANIFEST_LIMIT);
        let Err(ManifestError::Json(error)) = Manifest::parse(input.as_bytes()) else {
            panic!("expected preflight count rejection")
        };
        assert!(
            error
                .to_string()
                .contains("global timeline/reference count")
        );

        let mut value = valid();
        value["clips"][0]["durations_us"] = json!(vec![1u64; 50_001]);
        value["clips"][0]["variants"][0]["frame_blob_indices"] = json!(vec![0u32; 50_001]);
        let mut second = value["clips"][0]["variants"][0].clone();
        second["id"] = json!("high");
        value["clips"][0]["variants"]
            .as_array_mut()
            .unwrap()
            .push(second);
        let Err(ManifestError::Json(error)) = parse(&value) else {
            panic!("expected global reference rejection")
        };
        assert!(
            error
                .to_string()
                .contains("global timeline/reference count")
        );
    }

    #[test]
    fn oversized_strings_are_rejected_during_typed_deserialization() {
        for (pointer, limit) in [
            ("/build_key", 64),
            ("/builder/name", 64),
            ("/builder/version", 128),
            ("/clips/0/id", 64),
            ("/blobs/0/sha256", 64),
        ] {
            let mut value = valid();
            *value.pointer_mut(pointer).unwrap() = json!("a".repeat(limit + 1));
            assert!(
                matches!(parse(&value), Err(ManifestError::Json(_))),
                "{pointer}"
            );
        }
        let mut value = valid();
        value["clips"][0]["extra"] = json!({"durations_us":vec![1;SAMPLE_LIMIT+1]});
        // Counting is path-scoped: an unknown field is rejected by the final
        // typed pass, rather than interpreted as an extra clip timeline.
        let Err(ManifestError::Json(error)) = parse(&value) else {
            panic!("expected unknown field rejection")
        };
        assert!(error.to_string().contains("unknown field"));
    }
}
