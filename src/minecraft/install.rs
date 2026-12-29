//! 安装 Minecraft Java 版原版客户端，或使用 [`install_forge`] 同时安装 Forge。
//!
//! 用官方版本号 `id` 选择下载内容，用安装名 `name` 创建 `<versions>/<name>/`。
//! 原版目录中的 `<name>.json` 保留官方原文，客户端保存为 `<name>.jar`。
//! Forge 配置继承同级的原版目录，两个目录都需要保留。
//! 不同安装可以共用 libraries 和 assets，建议为每个安装单独指定 natives 目录。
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
//!     "1.21.4", "生存服", "libraries", "versions/生存服/natives", "assets", "versions", Console,
//! )?;
//! println!("已安装到 {}", version.client_jar.display());
//! for (path, reason) in &version.failed_downloads {
//!     eprintln!("跳过 {}，原因是 {reason}", path.display());
//! }
//! # Ok(())
//! # }
//! ```

mod assets;
mod files;
mod forge;
mod libraries;
mod natives;

pub use forge::{
    ForgeInstallResult, forge_installer_url, install_forge, install_forge_with_progress,
};

#[cfg(test)]
mod tests;

use super::invalid;
use super::version::{MANIFEST_URL, MinecraftVersion, MinecraftVersions};
use crate::api::download::{DownloadPool, DownloadSettings};
use crate::error::ZephyrError;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use steppe::{NoProgress, Progress, VariableNameStep};

const ASSET_BASE: &str = "https://resources.download.minecraft.net";
const VANILLA_STEPS: u64 = 7;

/// 安装结果。启动前可检查 [`Self::failed_downloads`]，确认依赖库和资源是否齐全。
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct InstalledVersion {
    pub version_json: PathBuf,
    pub client_jar: PathBuf,
    pub asset_index: PathBuf,
    /// 下载或校验失败的依赖库和资源文件，键为目标路径，值为失败原因。
    pub failed_downloads: BTreeMap<PathBuf, String>,
}

/// 将官方版本 `id` 同步安装到 `<versions>/<name>/`，校验并复用已有文件。
/// `name` 必须是单个目录名，也可以直接使用版本号。
///
/// 个别依赖库或资源文件下载失败时仍会写入版本 JSON，并在
/// [`InstalledVersion::failed_downloads`] 中列出失败项。使用相同参数重试可补齐文件。
pub fn install_vanilla(
    id: &str,
    name: &str,
    libraries: impl AsRef<Path>,
    natives: impl AsRef<Path>,
    assets: impl AsRef<Path>,
    versions: impl AsRef<Path>,
) -> Result<InstalledVersion, ZephyrError> {
    install_vanilla_with_progress(id, name, libraries, natives, assets, versions, NoProgress)
}

/// 同 [`install_vanilla`]，通过 [`Progress`] 报告当前阶段及已完成的阶段数。
/// 大批量下载期间，阶段名称还包含已处理的文件数。进度达到 100% 表示所有阶段已结束，
/// 如有跳过的下载，最后一个阶段会报告失败数量。
pub fn install_vanilla_with_progress(
    id: &str,
    name: &str,
    libraries: impl AsRef<Path>,
    natives: impl AsRef<Path>,
    assets: impl AsRef<Path>,
    versions: impl AsRef<Path>,
    progress: impl Progress,
) -> Result<InstalledVersion, ZephyrError> {
    let paths = Paths {
        libraries: libraries.as_ref(),
        natives: natives.as_ref(),
        assets: assets.as_ref(),
        versions: versions.as_ref(),
    };
    install(id, name, &paths, progress, MANIFEST_URL, ASSET_BASE)
}

struct Paths<'a> {
    libraries: &'a Path,
    natives: &'a Path,
    assets: &'a Path,
    versions: &'a Path,
}

type InstallResult<T> = Result<T, ZephyrError>;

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
                return Err(invalid(format!("SHA-1 mismatch for version {id}")));
            }
            data
        }
    };
    let version: Version = serde_json::from_slice(&bytes)
        .map_err(|e| invalid(format!("invalid metadata for version {id}: {e}")))?;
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
    name: &str,
    paths: &Paths<'_>,
    progress: impl Progress,
    manifest_url: &str,
    asset_base: &str,
) -> InstallResult<InstalledVersion> {
    let report = |current, stage: &str| {
        progress.update(VariableNameStep::<InstalledVersion>::new(
            stage,
            current,
            VANILLA_STEPS,
        ));
    };
    let result = install_base(id, name, paths, report, manifest_url, asset_base)?;
    report(VANILLA_STEPS, &result.completion_message());
    Ok(result)
}

impl InstalledVersion {
    fn completion_message(&self) -> String {
        match self.failed_downloads.len() {
            0 => "installed".into(),
            count => format!("{count} downloads failed"),
        }
    }
}

fn install_base(
    id: &str,
    name: &str,
    paths: &Paths<'_>,
    report: impl Fn(u64, &str),
    manifest_url: &str,
    asset_base: &str,
) -> InstallResult<InstalledVersion> {
    report(0, "version manifest");
    files::check_name(id)?;
    files::check_name(name)?;
    let game = files::child(paths.versions, name)?;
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
    let version_json = files::child(&game, &format!("{name}.json"))?;
    let (version, new_json) = metadata(&pool, &entry, &version_json)?;
    for dir in [game.as_path(), paths.libraries, paths.natives, paths.assets] {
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
    let client_jar = files::child(&game, &format!("{name}.jar"))?;
    let mut client = vec![(client_jar.clone(), version.downloads.client)];
    if let Some(config) = version.logging.and_then(|log| log.client) {
        files::check_name(&config.file.id)?;
        client.push((
            files::child(paths.assets, &format!("log_configs/{}", config.file.id))?,
            config.file.download,
        ));
    }

    report(2, "client");
    files::download_required(&pool, client)?;

    report(3, "libraries");
    let mut failed_downloads = files::download(&pool, libs, |done, total| {
        report(3, &format!("libraries {done}/{total}"))
    })?;

    report(4, "natives");
    for (archive, exclude) in archives {
        if failed_downloads.contains_key(&archive) {
            continue;
        }
        natives::extract(&archive, paths.natives, &exclude)
            .map_err(|e| invalid(format!("extract {}: {e}", archive.display())))?;
    }

    report(5, "asset index");
    files::download_required(&pool, [(asset_index.clone(), version.asset_index.download)])?;

    report(6, "assets");
    failed_downloads.extend(assets::install(
        &pool,
        paths.assets,
        &game,
        &asset_index,
        &version.asset_index.id,
        asset_base,
        |done, total| report(6, &format!("assets {done}/{total}")),
    )?);

    // Publish the official metadata even when individual downloads need a retry.
    if let Some(bytes) = new_json {
        files::write(&version_json, bytes.as_slice())
            .map_err(|e| invalid(format!("{}: {e}", version_json.display())))?;
    }
    Ok(InstalledVersion {
        version_json,
        client_jar,
        asset_index,
        failed_downloads,
    })
}
