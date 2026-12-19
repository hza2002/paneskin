//! Internal cache selection records and the packs pinned by a selection.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};

use super::store::{BuildKey, LeasedPack, StoreError, lowercase_digest};

pub(super) const MAX_SELECTION_BYTES: u64 = 4096;
const MAX_PROFILES: usize = 32;
/// Bound for a runtime worker's requested subset, independent of the full index.
pub const MAX_OPEN_PROFILES: usize = 8;

pub(super) fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 64
        && bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    version: u8,
    source_stamp: String,
    toolchain_fingerprint: String,
    #[serde(deserialize_with = "parse_profiles")]
    profiles: BTreeMap<String, BuildKey>,
    #[serde(default, deserialize_with = "parse_map")]
    profile_checksums: BTreeMap<String, String>,
}

impl Selection {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, StoreError> {
        let value: Self =
            serde_json::from_slice(bytes).map_err(|_| StoreError::InvalidSelection)?;
        if !matches!(
            (value.version, value.profile_checksums.is_empty()),
            (1, true) | (2, false)
        ) || !lowercase_digest(&value.source_stamp)
            || !lowercase_digest(&value.toolchain_fingerprint)
        {
            return Err(StoreError::InvalidSelection);
        }
        Ok(value)
    }

    pub fn source_stamp(&self) -> &str {
        &self.source_stamp
    }

    pub fn toolchain_fingerprint(&self) -> &str {
        &self.toolchain_fingerprint
    }

    pub fn profiles(&self) -> &BTreeMap<String, BuildKey> {
        &self.profiles
    }

    pub fn has_profile_checksums(&self) -> bool {
        self.version == 2
    }

    pub(super) fn check_all_profiles(&self, theme: &str) -> Result<(), StoreError> {
        if self.has_profile_checksums() && self.profile_checksums.len() != self.profiles.len() {
            return Err(StoreError::InvalidSelection);
        }
        for profile in self.profiles.keys() {
            self.checked_key(theme, profile)?;
        }
        Ok(())
    }

    pub(super) fn checked_key(&self, theme: &str, profile: &str) -> Result<&BuildKey, StoreError> {
        let key = self
            .profiles
            .get(profile)
            .ok_or(StoreError::ProfileMissing)?;
        if self.has_profile_checksums() {
            // Match paneskin_builtin._profile_checksums. Check only the
            // requested slot so a broken optional profile stays isolated.
            let data = [
                "paneskin-profile-v2",
                theme,
                &self.source_stamp,
                &self.toolchain_fingerprint,
                profile,
                key.as_str(),
            ]
            .join("\0");
            let expected = format!("{:x}", Sha256::digest(data));
            if self.profile_checksums.get(profile) != Some(&expected) {
                return Err(StoreError::InvalidSelection);
            }
        }
        Ok(key)
    }
}

fn parse_profiles<'de, D>(input: D) -> Result<BTreeMap<String, BuildKey>, D::Error>
where
    D: Deserializer<'de>,
{
    parse_map(input)?
        .into_iter()
        .map(|(name, key)| Ok((name, BuildKey::parse(&key).map_err(de::Error::custom)?)))
        .collect()
}

fn parse_map<'de, D>(input: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    struct Profiles;

    impl<'de> Visitor<'de> for Profiles {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a nonempty map of at most 32 distinct profile names to digests")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut profiles = BTreeMap::new();
            while let Some(name) = map.next_key::<String>()? {
                if profiles.len() == MAX_PROFILES
                    || !valid_name(&name)
                    || profiles.contains_key(&name)
                {
                    return Err(de::Error::custom(
                        "invalid, duplicate, or excess profile name",
                    ));
                }
                profiles.insert(name, map.next_value::<String>()?);
            }
            if profiles.is_empty() {
                return Err(de::Error::custom("missing profiles"));
            }
            Ok(profiles)
        }
    }

    input.deserialize_map(Profiles)
}

/// An immutable selection snapshot and its independently leased packs.
pub struct SelectedPacks {
    selection: Selection,
    packs: BTreeMap<String, LeasedPack>,
}

impl SelectedPacks {
    pub(super) fn new(selection: Selection, packs: BTreeMap<String, LeasedPack>) -> Self {
        Self { selection, packs }
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn packs(&self) -> &BTreeMap<String, LeasedPack> {
        &self.packs
    }
}

/// A single selection snapshot with per-profile results in requested order.
/// Unrequested profiles are not resolved, opened or leased. Failures in one
/// requested profile do not discard successfully pinned siblings.
pub struct SelectedProfiles {
    selection: Selection,
    packs: Vec<SelectedProfile>,
}

pub struct SelectedProfile {
    pub name: String,
    pub pack: Result<LeasedPack, StoreError>,
}

impl SelectedProfiles {
    pub(super) fn new(selection: Selection, packs: Vec<SelectedProfile>) -> Self {
        Self { selection, packs }
    }

    pub fn into_parts(self) -> (Selection, Vec<SelectedProfile>) {
        (self.selection, self.packs)
    }
}
