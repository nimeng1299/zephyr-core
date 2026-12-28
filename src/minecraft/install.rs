//! 安装 Mojang 官方的原版 Minecraft Java 版客户端。
//!
//! 四个目录相互独立。版本 JSON 和客户端 JAR 直接放在 `game` 下，
//! 不会再自动追加 `versions/<版本号>`。不同版本可以共用 libraries 和 assets，
//! 建议为每个版本单独指定 natives 目录。
//!
//! ```no_run
//! use steppe::{Progress, Step};
//! use zephyr_core::minecraft::install::install_vanilla_with_progress;
//!
//! struct Console;
//! impl Progress for Console {
//!     fn update(&self, step: impl Step) {
//!         println!("[{}/{}] {}", step.current(), step.total(), step.name());
//!     }
//! }
//!
//! # fn main() -> Result<(), zephyr_core::error::ZephyrError> {
//! let version = install_vanilla_with_progress(
//!     "1.21.4", "libraries", "versions/1.21.4/natives", "assets", "versions/1.21.4", Console,
//! )?;
//! println!("已安装到 {}", version.client_jar.display());
//! # Ok(())
//! # }
//! ```

mod assets;
mod files;
mod libraries;
mod natives;

#[cfg(test)]
mod tests;

use super::version::{MANIFEST_URL, MinecraftVersion, MinecraftVersions};
use crate::api::download::{DownloadPool, DownloadSettings};
use crate::error::ZephyrError;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use steppe::{NoProgress, Progress, VariableNameStep};

const ASSET_BASE: &str = "https://resources.download.minecraft.net";

/// 成功安装后可供启动器读取的文件。
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct InstalledVersion {
    pub version_json: PathBuf,
    pub client_jar: PathBuf,
    pub asset_index: PathBuf,
}

/// 按官方版本 ID 同步安装原版客户端，校验并复用已有文件。
pub fn install_vanilla(
    id: &str,
    libraries: impl AsRef<Path>,
    natives: impl AsRef<Path>,
    assets: impl AsRef<Path>,
    game: impl AsRef<Path>,
) -> Result<InstalledVersion, ZephyrError> {
    install_vanilla_with_progress(id, libraries, natives, assets, game, NoProgress)
}

/// 同 [`install_vanilla`]，通过 [`Progress`] 报告当前阶段及已完成的阶段数。
/// 大批量下载期间，阶段名称还包含已处理的文件数。只有全部安装成功才会达到 100%。
pub fn install_vanilla_with_progress(
    id: &str,
    libraries: impl AsRef<Path>,
    natives: impl AsRef<Path>,
    assets: impl AsRef<Path>,
    game: impl AsRef<Path>,
    progress: impl Progress,
) -> Result<InstalledVersion, ZephyrError> {
    let paths = Paths {
        libraries: libraries.as_ref(),
        natives: natives.as_ref(),
        assets: assets.as_ref(),
        game: game.as_ref(),
    };
    install(id, &paths, progress, MANIFEST_URL, ASSET_BASE)
}

struct Paths<'a> {
    libraries: &'a Path,
    natives: &'a Path,
    assets: &'a Path,
    game: &'a Path,
}

type InstallResult<T> = Result<T, ZephyrError>;

fn invalid(message: impl Into<String>) -> ZephyrError {
    ZephyrError::MinecraftError(message.into())
}

#[derive(Deserialize)]
struct Download {
    url: String,
    sha1: String,
    size: u64,
}

#[derive(Deserialize)]
struct NamedDownload {
    id: String,
    #[serde(flatten)]
    download: Download,
}

#[derive(Deserialize)]
struct Version {
    id: String,
    downloads: VersionDownloads,
    #[serde(rename = "assetIndex")]
    asset_index: NamedDownload,
    libraries: Vec<libraries::Library>,
    logging: Option<Logging>,
}

#[derive(Deserialize)]
struct VersionDownloads {
    client: Download,
}

#[derive(Deserialize)]
struct Logging {
    client: Option<LogConfig>,
}

#[derive(Deserialize)]
struct LogConfig {
    file: NamedDownload,
}

/// Return the parsed metadata and, only for a cache miss, the original bytes to publish.
fn metadata(
    pool: &DownloadPool,
    entry: &MinecraftVersion,
    path: &Path,
) -> InstallResult<(Version, Option<Vec<u8>>)> {
    let id = &entry.id;
    files::check_hash(&entry.sha1)?;
    let cached = fs::read(path)
        .ok()
        .filter(|bytes| files::sha1(bytes).eq_ignore_ascii_case(&entry.sha1));
    let fresh = cached.is_none();
    let bytes = match cached {
        Some(bytes) => bytes,
        None => {
            let data = pool
                .download_to_memory(&entry.url)
                .map_err(ZephyrError::DownloadError)?;
            if !files::sha1(&data).eq_ignore_ascii_case(&entry.sha1) {
                return Err(invalid(format!("SHA-1 mismatch for {id}.json")));
            }
            data
        }
    };
    let version: Version = serde_json::from_slice(&bytes)
        .map_err(|e| invalid(format!("invalid version {id}.json: {e}")))?;
    if version.id != *id {
        return Err(invalid(format!(
            "expected version {id}, found {}",
            version.id
        )));
    }
    Ok((version, fresh.then_some(bytes)))
}

fn install(
    id: &str,
    paths: &Paths<'_>,
    progress: impl Progress,
    manifest_url: &str,
    asset_base: &str,
) -> InstallResult<InstalledVersion> {
    let report = |current, name: &str| {
        progress.update(VariableNameStep::<InstalledVersion>::new(name, current, 7));
    };
    report(0, "version manifest");
    files::check_name(id)?;
    let entry = MinecraftVersions::fetch(manifest_url)?
        .versions
        .into_iter()
        .find(|entry| entry.id == id)
        .ok_or_else(|| invalid(format!("unknown Minecraft version: {id}")))?;

    report(1, "version metadata");
    let pool = DownloadPool::with_settings(
        DownloadSettings::new()
            .with_parallelism(8)
            .with_timeout(Duration::from_secs(180)),
    );
    let version_json = files::child(paths.game, &format!("{id}.json"))?;
    let (version, new_json) = metadata(&pool, &entry, &version_json)?;
    for dir in [paths.game, paths.libraries, paths.natives, paths.assets] {
        fs::create_dir_all(dir).map_err(|e| invalid(format!("{}: {e}", dir.display())))?;
    }
    let artifacts = libraries::select(version.libraries)?;
    let mut libs = Vec::new();
    let mut archives = Vec::new();
    for artifact in artifacts {
        let path = files::child(paths.libraries, &artifact.path)?;
        if let Some(exclude) = artifact.extract {
            archives.push((path.clone(), exclude));
        }
        libs.push((path, artifact.download));
    }
    files::check_name(&version.asset_index.id)?;
    let asset_index = files::child(
        paths.assets,
        &format!("indexes/{}.json", version.asset_index.id),
    )?;
    let client_jar = files::child(paths.game, &format!("{id}.jar"))?;
    let mut client = vec![(client_jar.clone(), version.downloads.client)];
    if let Some(config) = version.logging.and_then(|log| log.client) {
        files::check_name(&config.file.id)?;
        client.push((
            files::child(paths.assets, &format!("log_configs/{}", config.file.id))?,
            config.file.download,
        ));
    }

    report(2, "client");
    files::download(&pool, client, |_, _| {})?;

    report(3, "libraries");
    files::download(&pool, libs, |done, total| {
        report(3, &format!("libraries {done}/{total}"))
    })?;

    report(4, "natives");
    for (archive, exclude) in archives {
        natives::extract(&archive, paths.natives, &exclude)
            .map_err(|e| invalid(format!("extract {}: {e}", archive.display())))?;
    }

    report(5, "asset index");
    files::download(
        &pool,
        [(asset_index.clone(), version.asset_index.download)],
        |_, _| {},
    )?;

    report(6, "assets");
    assets::install(
        &pool,
        paths,
        &asset_index,
        &version.asset_index.id,
        asset_base,
        |done, total| report(6, &format!("assets {done}/{total}")),
    )?;

    // Publish the unmodified JSON only once all of the files it describes exist.
    if let Some(bytes) = new_json {
        files::write(&version_json, bytes.as_slice())
            .map_err(|e| invalid(format!("{}: {e}", version_json.display())))?;
    }
    report(7, "installed");
    Ok(InstalledVersion {
        version_json,
        client_jar,
        asset_index,
    })
}
