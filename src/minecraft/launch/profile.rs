use super::arguments::Arguments;
use crate::error::ZephyrError;
use crate::minecraft::{invalid, paths, rules};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Profile {
    inherits_from: Option<String>,
    jar: Option<String>,
    #[serde(skip)]
    pub client: PathBuf,
    pub main_class: Option<String>,
    pub java_version: Option<JavaVersion>,
    pub asset_index: Option<NamedFile>,
    pub assets: Option<String>,
    pub logging: Option<Logging>,
    #[serde(default)]
    pub libraries: Vec<Library>,
    #[serde(default)]
    pub arguments: Arguments,
    minecraft_arguments: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct JavaVersion {
    #[serde(rename = "majorVersion")]
    pub major_version: u32,
}

#[derive(Deserialize)]
pub(super) struct NamedFile {
    pub id: String,
}

#[derive(Deserialize)]
pub(super) struct Logging {
    pub client: Option<LogConfig>,
}

#[derive(Deserialize)]
pub(super) struct LogConfig {
    pub argument: String,
    pub file: NamedFile,
}

#[derive(Deserialize)]
pub(super) struct Library {
    name: Option<String>,
    rules: Option<Vec<rules::Rule>>,
    downloads: Option<Downloads>,
}

#[derive(Deserialize)]
struct Downloads {
    artifact: Option<Artifact>,
}

#[derive(Deserialize)]
struct Artifact {
    path: String,
}

impl Library {
    pub fn classpath_entry(&self, libraries: &Path) -> Result<Option<PathBuf>, ZephyrError> {
        if !rules::allowed(self.rules.as_deref())? {
            return Ok(None);
        }
        let relative = match &self.downloads {
            Some(downloads) => match &downloads.artifact {
                Some(artifact) => artifact.path.clone(),
                // Legacy classifier-only JARs were extracted into natives during installation.
                None => return Ok(None),
            },
            None => maven_path(self.name.as_deref().unwrap_or_default())?,
        };
        paths::child(libraries, &relative).map(Some)
    }
}

// Loader profiles can specify just group:artifact:version[:classifier][@extension].
fn maven_path(coordinate: &str) -> Result<String, ZephyrError> {
    let (name, ext) = coordinate.split_once('@').unwrap_or((coordinate, "jar"));
    let parts: Vec<_> = name.split(':').collect();
    let [group, artifact, version, rest @ ..] = parts.as_slice() else {
        return Err(invalid(format!("invalid library coordinate: {coordinate}")));
    };
    if rest.len() > 1 || parts.iter().any(|s| s.is_empty()) || ext.is_empty() {
        return Err(invalid(format!("invalid library coordinate: {coordinate}")));
    }
    let group = group.replace('.', "/");
    let suffix = rest.first().map(|s| format!("-{s}")).unwrap_or_default();
    Ok(format!(
        "{group}/{artifact}/{version}/{artifact}-{version}{suffix}.{ext}"
    ))
}

/// Read parents only from sibling version directories. The installation name can differ from id.
pub(super) fn load(game: &Path) -> Result<Profile, ZephyrError> {
    let versions = game
        .parent()
        .ok_or_else(|| invalid("missing versions directory"))?;
    let mut directory = game.to_owned();
    let mut chain: Vec<Profile> = Vec::new();
    loop {
        let name = directory
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| invalid("invalid version directory name"))?;
        let file = directory.join(format!("{name}.json"));
        if chain.len() >= 32 {
            return Err(invalid(format!(
                "cyclic or excessive inheritsFrom at {}",
                file.display()
            )));
        }
        let bytes = fs::read(&file)
            .map_err(|e| invalid(format!("read launch profile {}: {e}", file.display())))?;
        let mut profile: Profile =
            serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes))
                .map_err(|e| invalid(format!("invalid launch profile {}: {e}", file.display())))?;
        if let Some(jar) = &profile.jar {
            paths::check_name(jar)?;
            profile.client = paths::child(versions, &format!("{jar}/{jar}.jar"))?;
        } else {
            profile.client = directory.join(format!("{name}.jar"));
        }
        let Some(parent) = profile.inherits_from.take() else {
            while let Some(mut child) = chain.pop() {
                child.inherit(profile);
                profile = child;
            }
            if let Some(legacy) = profile.minecraft_arguments.take() {
                profile.arguments.legacy(&legacy)?;
            }
            return Ok(profile);
        };
        paths::check_name(&parent)?;
        directory = paths::child(versions, &parent)?;
        chain.push(profile);
    }
}

impl Profile {
    fn inherit(&mut self, mut parent: Profile) {
        if self.jar.is_none() && !self.client.is_file() {
            self.client = parent.client;
        }
        self.main_class = self.main_class.take().or(parent.main_class);
        self.java_version = self.java_version.take().or(parent.java_version);
        self.asset_index = self.asset_index.take().or(parent.asset_index);
        self.assets = self.assets.take().or(parent.assets);
        self.logging = self.logging.take().or(parent.logging);
        // Prefer the loader's libraries, but keep the base game's arguments first.
        self.libraries.append(&mut parent.libraries);
        let replace_game = self
            .minecraft_arguments
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if !replace_game {
            self.minecraft_arguments = parent.minecraft_arguments;
        }
        self.arguments.inherit(parent.arguments, replace_game);
    }
}
