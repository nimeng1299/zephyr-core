use super::{fetch_manifest, invalid};
use crate::error::ZephyrError;
use std::collections::BTreeMap;

const FORGE_MANIFEST_URL: &str =
    "https://files.minecraftforge.net/net/minecraftforge/forge/maven-metadata.json";

/// 同步获取 Forge 官方 Maven 清单中所有 Minecraft 版本的全部构建。
pub fn get_forge_versions() -> Result<ForgeVersions, ZephyrError> {
    ForgeVersions::get_forge_versions()
}

/// Forge 版本清单。同一 Minecraft 版本下的构建保留官方清单中的顺序。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForgeVersions {
    pub versions: Vec<ForgeVersion>,
}

/// 一个 Forge 构建，包括旧版可能附带的分支名。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForgeVersion {
    /// 对应的 Minecraft 版本，如 `1.7.10`。
    pub minecraft_version: String,
    /// 不含游戏版本和分支的 Forge 版本，如 `10.13.4.1614`。
    pub forge_version: String,
    /// 分支名可能与游戏版本不同，如 `1710ls`。
    pub branch: Option<String>,
    /// 官方 Maven 版本原文，如 `1.7.10-10.13.4.1614-1.7.10`。
    pub maven_version: String,
}

impl ForgeVersions {
    /// 从 Forge 官方服务器获取完整版本清单。
    pub fn get_forge_versions() -> Result<Self, ZephyrError> {
        Self::from_json(&fetch_manifest(FORGE_MANIFEST_URL, "Forge")?)
    }

    /// 离线解析 Forge 的 `maven-metadata.json`，每个键对应一个 Minecraft 版本。
    pub fn from_json(json: &str) -> Result<Self, ZephyrError> {
        let groups: BTreeMap<String, Vec<String>> =
            serde_json::from_str(json).map_err(parse_error)?;
        let mut versions = Vec::new();
        for (minecraft_version, builds) in groups {
            if minecraft_version.trim().is_empty() {
                return Err(parse_error("empty Minecraft version"));
            }
            let prefix = format!("{minecraft_version}-");
            for maven_version in builds {
                let build = maven_version.strip_prefix(&prefix).ok_or_else(|| {
                    parse_error(format!(
                        "version '{maven_version}' does not match Minecraft '{minecraft_version}'"
                    ))
                })?;
                let (forge_version, branch) = match build.split_once('-') {
                    Some((version, branch)) => (version, Some(branch)),
                    None => (build, None),
                };
                if forge_version.trim().is_empty() || branch.is_some_and(|s| s.trim().is_empty()) {
                    return Err(parse_error(format!(
                        "invalid Forge version '{maven_version}'"
                    )));
                }
                versions.push(ForgeVersion {
                    minecraft_version: minecraft_version.clone(),
                    forge_version: forge_version.to_owned(),
                    branch: branch.map(str::to_owned),
                    maven_version,
                });
            }
        }
        Ok(Self { versions })
    }
}

fn parse_error(message: impl std::fmt::Display) -> ZephyrError {
    invalid(format!(
        "failed to parse Forge version manifest JSON: {message}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_every_build_and_preserves_order_within_each_game_version() {
        let manifest = ForgeVersions::from_json(
            r#"{
                "1.20.1": ["1.20.1-47.2.0", "1.20.1-47.2.9", "1.20.1-47.2.10"],
                "1.12.2": ["1.12.2-14.23.5.2860"]
            }"#,
        )
        .unwrap();
        assert_eq!(manifest.versions.len(), 4);
        let builds: Vec<_> = manifest
            .versions
            .iter()
            .filter(|v| v.minecraft_version == "1.20.1")
            .map(|v| v.forge_version.as_str())
            .collect();
        assert_eq!(builds, ["47.2.0", "47.2.9", "47.2.10"]);
        assert!(manifest.versions.iter().all(|v| v.branch.is_none()));
    }

    #[test]
    fn separates_legacy_branches_without_changing_maven_versions() {
        let manifest = ForgeVersions::from_json(
            r#"{"1.7.10": ["1.7.10-10.13.3.1389-1710ls", "1.7.10-10.13.4.1614-1.7.10"]}"#,
        )
        .unwrap();
        let versions = manifest.versions;
        assert_eq!(versions[0].forge_version, "10.13.3.1389");
        assert_eq!(versions[0].branch.as_deref(), Some("1710ls"));
        assert_eq!(versions[0].maven_version, "1.7.10-10.13.3.1389-1710ls");
        assert_eq!(versions[1].forge_version, "10.13.4.1614");
        assert_eq!(versions[1].branch.as_deref(), Some("1.7.10"));
        assert_eq!(versions[1].maven_version, "1.7.10-10.13.4.1614-1.7.10");
    }

    #[test]
    fn rejects_malformed_or_mismatched_builds_instead_of_returning_a_partial_list() {
        for json in [
            "not json",
            "[]",
            r#"{"": []}"#,
            r#"{"1.20.1": "1.20.1-47.2.0"}"#,
            r#"{"1.20.1": ["1.20.1-47.2.0", null]}"#,
            r#"{"1.20": ["1.20.1-47.2.0"]}"#,
            r#"{"1.20.1": ["1.20.1-"]}"#,
            r#"{"1.20.1": ["1.20.1-47.2.0-"]}"#,
        ] {
            let error = ForgeVersions::from_json(json).unwrap_err();
            assert!(
                error.to_string().contains("parse Forge version manifest"),
                "{json}"
            );
        }
    }
}
