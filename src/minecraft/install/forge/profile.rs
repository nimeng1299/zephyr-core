//! Read the installer's declared profile ID and verify its client outputs.

use super::super::libraries;
use super::{InstallResult, check_name, child, files, invalid};
use crate::minecraft::paths::maven_path;
use serde::{Deserialize, de::DeserializeOwned};
use std::fs::File;
use std::io::Cursor;
use zip::ZipArchive;

pub(super) struct InstallerProfile {
    pub minecraft: String,
    pub version: String,
    pub libraries: Vec<libraries::Artifact>,
    patched: Option<(String, String)>,
}

fn read_json<T: DeserializeOwned>(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    name: &str,
) -> InstallResult<T> {
    let file = archive
        .by_name(name)
        .map_err(|e| invalid(format!("missing Forge {name}: {e}")))?;
    serde_json::from_reader(file)
        .map_err(|e| invalid(format!("invalid or unsupported Forge {name}: {e}")))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientProfile {
    id: String,
    inherits_from: String,
    main_class: String,
    libraries: Vec<libraries::Library>,
}

impl ClientProfile {
    fn validate(&self, minecraft: &str, id: &str) -> InstallResult<()> {
        if self.id != id || self.inherits_from != minecraft || self.main_class.trim().is_empty() {
            return Err(invalid(format!("invalid Forge client profile for {id}")));
        }
        Ok(())
    }
}

pub(super) fn installer_profile(bytes: &[u8], minecraft: &str) -> InstallResult<InstallerProfile> {
    #[derive(Deserialize)]
    struct Manifest {
        minecraft: String,
        version: String,
        json: String,
        #[serde(default)]
        data: serde_json::Value,
        #[serde(default)]
        libraries: Vec<libraries::Library>,
    }

    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| invalid(format!("invalid Forge installer JAR: {e}")))?;
    let mut manifest: Manifest = read_json(&mut archive, "install_profile.json")?;
    check_name(&manifest.version)?;
    if manifest.minecraft != minecraft || manifest.version.eq_ignore_ascii_case(minecraft) {
        return Err(invalid(format!(
            "invalid Forge parent for Minecraft {minecraft}"
        )));
    }
    let client: ClientProfile = read_json(&mut archive, manifest.json.trim_start_matches('/'))?;
    client.validate(minecraft, &manifest.version)?;
    manifest.libraries.extend(client.libraries);
    // Some Forge versions (including 47.2.0) only declare the patched JAR here.
    let patched = match (
        manifest.data["PATCHED"]["client"].as_str(),
        manifest.data["PATCHED_SHA"]["client"].as_str(),
    ) {
        (Some(path), Some(hash)) if path.starts_with('[') && path.ends_with(']') => {
            let hash = hash.trim_matches('\'');
            files::check_hash(hash)?;
            Some((maven_path(&path[1..path.len() - 1])?, hash.to_owned()))
        }
        _ => None,
    };
    Ok(InstallerProfile {
        patched,
        minecraft: manifest.minecraft,
        version: manifest.version,
        libraries: libraries::select(manifest.libraries)?,
    })
}

impl InstallerProfile {
    pub(super) fn verify_output(
        &self,
        bytes: &[u8],
        staged: &std::path::Path,
    ) -> InstallResult<()> {
        let version: ClientProfile = serde_json::from_slice(bytes)
            .map_err(|e| invalid(format!("invalid Forge profile: {e}")))?;
        version.validate(&self.minecraft, &self.version)?;
        // Empty URLs denote bundled or processor-generated libraries. They are required too.
        for artifact in libraries::select(version.libraries)? {
            let file = child(staged, &artifact.path)?;
            if !files::matches_file(&file, &artifact.download)
                .map_err(|e| invalid(format!("read {}: {e}", file.display())))?
            {
                return Err(invalid(format!(
                    "missing or invalid Forge library: {}",
                    artifact.path
                )));
            }
        }

        if let Some((relative, expected)) = &self.patched {
            let path = child(staged, relative)?;
            let actual = File::open(&path).and_then(files::file_hash).map_err(|e| {
                invalid(format!("read patched Forge client {}: {e}", path.display()))
            })?;
            if !expected.eq_ignore_ascii_case(&actual) {
                return Err(invalid(format!(
                    "SHA-1 mismatch for patched Forge client {relative}"
                )));
            }
        }
        Ok(())
    }
}
