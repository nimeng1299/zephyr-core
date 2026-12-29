mod forge;

pub use forge::{ForgeVersion, ForgeVersions, get_forge_versions};

use super::invalid;
use crate::error::ZephyrError;
use serde_json::{Map, Value};
use std::time::Duration;

pub(super) const MANIFEST_URL: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

fn fetch_manifest(url: &str, name: &str) -> Result<String, ZephyrError> {
    let mut response = ureq::get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .call()
        .map_err(|error| {
            invalid(format!(
                "failed to fetch {name} version manifest from {url}: {error}"
            ))
        })?;

    response.body_mut().read_to_string().map_err(|error| {
        invalid(format!(
            "failed to read {name} version manifest from {url}: {error}"
        ))
    })
}

pub fn get_minecraft_versions() -> Result<MinecraftVersions, ZephyrError> {
    MinecraftVersions::get_minecraft_versions()
}

/// The version manifest returned by Mojang's piston metadata service.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MinecraftVersions {
    pub latest: MinecraftLatest,
    pub versions: Vec<MinecraftVersion>,
}

impl MinecraftVersions {
    /// Fetch and parse the current Minecraft version manifest synchronously.
    pub fn get_minecraft_versions() -> Result<Self, ZephyrError> {
        Self::fetch(MANIFEST_URL)
    }

    pub(super) fn fetch(url: &str) -> Result<Self, ZephyrError> {
        Self::from_json(&fetch_manifest(url, "Minecraft")?)
    }

    /// Parse a version manifest JSON document returned by Mojang.
    ///
    /// Keeping parsing separate from the network request makes the result
    /// testable and lets callers parse a cached manifest without performing
    /// another request.
    pub fn from_json(json: &str) -> Result<Self, ZephyrError> {
        let document: Value =
            serde_json::from_str(json).map_err(|error| parse_error(error.to_string()))?;
        let root = document
            .as_object()
            .ok_or_else(|| parse_error("manifest root must be a JSON object"))?;

        let latest_object = root
            .get("latest")
            .and_then(Value::as_object)
            .ok_or_else(|| parse_error("manifest field 'latest' must be a JSON object"))?;
        let latest = MinecraftLatest {
            release: required_string(latest_object, "release", "latest")?,
            snapshot: required_string(latest_object, "snapshot", "latest")?,
        };

        let versions = match root.get("versions") {
            None => Vec::new(),
            Some(value) => value
                .as_array()
                .ok_or_else(|| parse_error("manifest field 'versions' must be a JSON array"))?
                .iter()
                .enumerate()
                .map(|(index, value)| parse_version(value, index))
                .collect::<Result<Vec<_>, _>>()?,
        };

        Ok(Self { latest, versions })
    }

    /// Alias for [`Self::from_json`].
    pub fn parse(json: &str) -> Result<Self, ZephyrError> {
        Self::from_json(json)
    }
}

/// The latest release and snapshot identifiers in a version manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MinecraftLatest {
    pub release: String,
    pub snapshot: String,
}

/// Metadata for one Minecraft version.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MinecraftVersion {
    pub id: String,
    pub version_type: String,
    pub url: String,
    pub time: String,
    pub release_time: String,
    pub sha1: String,
    pub compliance_level: u32,
}

fn parse_version(value: &Value, index: usize) -> Result<MinecraftVersion, ZephyrError> {
    let object = value.as_object().ok_or_else(|| {
        parse_error(format!(
            "manifest version at index {index} must be a JSON object"
        ))
    })?;

    let context = format!("version at index {index}");
    Ok(MinecraftVersion {
        id: required_string(object, "id", &context)?,
        version_type: required_string(object, "type", &context)?,
        url: required_string(object, "url", &context)?,
        time: required_string(object, "time", &context)?,
        release_time: required_string(object, "releaseTime", &context)?,
        sha1: required_string(object, "sha1", &context)?,
        compliance_level: required_u32(object, "complianceLevel", &context)?,
    })
}

fn required_string(
    object: &Map<String, Value>,
    field: &str,
    context: &str,
) -> Result<String, ZephyrError> {
    object
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| parse_error(format!("{context} field '{field}' must be a string")))
}

fn required_u32(
    object: &Map<String, Value>,
    field: &str,
    context: &str,
) -> Result<u32, ZephyrError> {
    object
        .get(field)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| {
            parse_error(format!(
                "{context} field '{field}' must be an unsigned 32-bit integer"
            ))
        })
}

fn parse_error(message: impl Into<String>) -> ZephyrError {
    ZephyrError::MinecraftError(format!(
        "failed to parse Minecraft version manifest JSON: {}",
        message.into()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mojang_version_manifest() {
        let manifest = MinecraftVersions::from_json(
            r#"{
                "latest": {"release": "1.21.4", "snapshot": "25w01a"},
                "versions": [{
                    "id": "1.21.4",
                    "type": "release",
                    "url": "https://example.invalid/1.21.4.json",
                    "time": "2024-12-03T12:00:00+00:00",
                    "releaseTime": "2024-12-03T12:00:00+00:00",
                    "sha1": "0123456789abcdef0123456789abcdef01234567",
                    "complianceLevel": 1
                }]
            }"#,
        )
        .expect("manifest should parse");

        assert_eq!(manifest.latest.release, "1.21.4");
        assert_eq!(manifest.latest.snapshot, "25w01a");
        assert_eq!(manifest.versions.len(), 1);
        assert_eq!(manifest.versions[0].id, "1.21.4");
        assert_eq!(manifest.versions[0].version_type, "release");
        assert_eq!(manifest.versions[0].compliance_level, 1);
    }

    #[test]
    fn rejects_invalid_manifest_json() {
        let error = MinecraftVersions::from_json("not json")
            .expect_err("invalid JSON should return an error");
        assert!(
            error
                .to_string()
                .contains("parse Minecraft version manifest")
        );
    }
}
