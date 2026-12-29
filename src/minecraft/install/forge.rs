//! 在单独的游戏根目录中运行官方客户端安装器，隔离启动器配置和安装中间文件。

use super::{
    ASSET_BASE, InstallResult, InstalledVersion, MANIFEST_URL, Paths, VANILLA_STEPS, files,
    install_base, invalid,
};
use crate::api::download::{DownloadPool, DownloadSettings};
use crate::error::ZephyrError;
use crate::java::version::get_java_version;
use crate::minecraft::paths::{check_name, child, is_real_directory};
use profile::{InstallerProfile, installer_profile};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use steppe::{NoProgress, Progress, VariableNameStep};

mod profile;
#[cfg(test)]
mod tests;

const FORGE_MAVEN: &str = "https://maven.minecraftforge.net/net/minecraftforge/forge";
const STEPS: u64 = VANILLA_STEPS + 3;

/// Forge 客户端安装结果。启动时传入 `version_json` 所在的目录。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForgeInstallResult {
    /// 原版父版本，包含可能需要重试的依赖库和资源下载。
    pub vanilla: InstalledVersion,
    /// 以安装名保存的 Forge 启动配置。
    pub version_json: PathBuf,
    /// 仅在安装器生成独立客户端时存在。通常直接继承原版 JAR。
    pub client_jar: Option<PathBuf>,
    /// 已校验的官方安装器缓存路径。
    pub installer: PathBuf,
    /// Forge 生成的原始配置 ID，可能与本地安装名不同。
    pub profile_id: String,
}

fn maven_version(minecraft: &str, forge: &str) -> InstallResult<String> {
    // Neither argument may introduce a URL delimiter, escape or path segment.
    for part in [minecraft, forge] {
        check_name(part)?;
        if !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b))
        {
            return Err(invalid(format!("invalid version: {part:?}")));
        }
    }
    if forge.contains('-') {
        let build = forge
            .strip_prefix(&format!("{minecraft}-"))
            .ok_or_else(|| {
                invalid(format!(
                    "Forge {forge} does not match Minecraft {minecraft}"
                ))
            })?;
        if build.split('-').any(str::is_empty) {
            return Err(invalid(format!("invalid Forge version: {forge}")));
        }
        Ok(forge.into())
    } else {
        Ok(format!("{minecraft}-{forge}"))
    }
}

fn installer_path(maven: &str) -> String {
    format!("{maven}/forge-{maven}-installer.jar")
}

/// 构造 Forge 官方下载地址。可传短版本号 `47.2.0` 或完整 Maven 版本号，
/// 含分支的构建请传 `ForgeVersion::maven_version` 原文。
pub fn forge_installer_url(minecraft: &str, forge: &str) -> Result<String, ZephyrError> {
    let maven = maven_version(minecraft, forge)?;
    Ok(format!("{FORGE_MAVEN}/{}", installer_path(&maven)))
}

/// 同步安装原版和支持 `--installClient` 的官方 Forge 客户端。
///
/// 原版保存在 `versions/<minecraft>/`，Forge 保存在 `versions/<name>/`，两者不能同名。
/// `java` 可以是 JDK 目录、Java 可执行文件或 PATH 中的 `java`。
/// 返回后检查 `vanilla.failed_downloads`，其含义与 [`super::install_vanilla`] 相同。
#[allow(clippy::too_many_arguments)]
pub fn install_forge(
    minecraft: &str,
    forge: &str,
    name: &str,
    java: impl AsRef<Path>,
    libraries: impl AsRef<Path>,
    natives: impl AsRef<Path>,
    assets: impl AsRef<Path>,
    versions: impl AsRef<Path>,
) -> Result<ForgeInstallResult, ZephyrError> {
    install_forge_with_progress(
        minecraft, forge, name, java, libraries, natives, assets, versions, NoProgress,
    )
}

/// 与 [`install_forge`] 相同，使用同一进度条报告原版下载和 Forge 安装阶段。
#[allow(clippy::too_many_arguments)]
pub fn install_forge_with_progress(
    minecraft: &str,
    forge: &str,
    name: &str,
    java: impl AsRef<Path>,
    libraries: impl AsRef<Path>,
    natives: impl AsRef<Path>,
    assets: impl AsRef<Path>,
    versions: impl AsRef<Path>,
    progress: impl Progress,
) -> Result<ForgeInstallResult, ZephyrError> {
    let paths = Paths {
        libraries: libraries.as_ref(),
        natives: natives.as_ref(),
        assets: assets.as_ref(),
        versions: versions.as_ref(),
    };
    let maven = maven_version(minecraft, forge)?;
    check_name(name)?;
    if name.eq_ignore_ascii_case(minecraft) {
        return Err(invalid(
            "Forge installation name must differ from its vanilla parent",
        ));
    }
    let destination = child(paths.versions, name)?;
    let version_json = child(&destination, &format!("{name}.json"))?;
    let mut java = get_java_version(java)?.path;
    if java.components().count() > 1 || java.is_file() {
        java = std::path::absolute(&java).map_err(|e| ZephyrError::JavaError(e.to_string()))?;
    }
    let report = |current, stage: &str| {
        progress.update(VariableNameStep::<ForgeInstallResult>::new(
            stage, current, STEPS,
        ));
    };

    report(0, "Forge installer");
    let relative = installer_path(&maven);
    let installer = child(
        paths.libraries,
        &format!("net/minecraftforge/forge/{relative}"),
    )?;
    let bytes = download_installer(&format!("{FORGE_MAVEN}/{relative}"), &installer)?;
    let profile = installer_profile(&bytes, minecraft)?;

    let vanilla = install_base(
        minecraft,
        minecraft,
        &paths,
        |step, stage| report(step + 1, stage),
        MANIFEST_URL,
        ASSET_BASE,
    )?;

    report(STEPS - 2, "Forge client");
    let stage =
        tempfile::tempdir().map_err(|e| invalid(format!("create Forge work directory: {e}")))?;
    let root = stage.path();
    prepare(root, &vanilla, &bytes, &profile, paths.libraries)?;
    run_installer(&java, root)?;

    report(STEPS - 1, "Forge profile");
    let client_jar = publish(root, &profile, paths.libraries, &version_json)?;
    report(STEPS, &vanilla.completion_message());
    Ok(ForgeInstallResult {
        vanilla,
        version_json,
        client_jar,
        installer,
        profile_id: profile.version,
    })
}

fn download_installer(url: &str, cache: &Path) -> InstallResult<Vec<u8>> {
    let pool =
        DownloadPool::with_settings(DownloadSettings::new().with_timeout(Duration::from_secs(180)));
    let checksum = pool
        .download_to_memory(format!("{url}.sha1"))
        .map_err(ZephyrError::DownloadError)?;
    let checksum = String::from_utf8_lossy(&checksum);
    let expected = checksum.trim();
    files::check_hash(expected)?;
    if let Ok(bytes) = fs::read(cache)
        && files::sha1(&bytes).eq_ignore_ascii_case(expected)
    {
        return Ok(bytes);
    }
    let bytes = pool
        .download_to_memory(url)
        .map_err(ZephyrError::DownloadError)?;
    if !files::sha1(&bytes).eq_ignore_ascii_case(expected) {
        return Err(invalid(format!("SHA-1 mismatch for {url}")));
    }
    write(cache, bytes.as_slice())?;
    Ok(bytes)
}

fn write(path: &Path, input: impl Read) -> InstallResult<()> {
    files::write(path, input).map_err(|e| invalid(format!("write {}: {e}", path.display())))
}

fn copy(source: &Path, target: &Path) -> InstallResult<()> {
    if target.is_file()
        && files::same_contents(source, target)
            .map_err(|e| invalid(format!("compare {}: {e}", target.display())))?
    {
        return Ok(());
    }
    let file =
        File::open(source).map_err(|e| invalid(format!("read {}: {e}", source.display())))?;
    write(target, file)
}

fn prepare(
    root: &Path,
    vanilla: &InstalledVersion,
    installer: &[u8],
    profile: &InstallerProfile,
    libraries: &Path,
) -> InstallResult<()> {
    // Use the verified bytes, even if another installation replaces the shared cache.
    write(&root.join("installer.jar"), installer)?;
    write(
        &root.join("launcher_profiles.json"),
        br#"{"profiles":{}}"#.as_slice(),
    )?;
    let mc = &profile.minecraft;
    let game = root.join("versions").join(mc);
    copy(&vanilla.client_jar, &game.join(format!("{mc}.jar")))?;
    copy(&vanilla.version_json, &game.join(format!("{mc}.json")))?;

    // Only seed jars declared by this installer. Never link a shared file into the processor workspace.
    let staged = root.join("libraries");
    for artifact in &profile.libraries {
        let cached = child(libraries, &artifact.path)?;
        if files::matches_file(&cached, &artifact.download).unwrap_or(false) {
            copy(&cached, &child(&staged, &artifact.path)?)?;
        }
    }
    Ok(())
}

fn run_installer(java: &Path, root: &Path) -> InstallResult<()> {
    let output = Command::new(java)
        .args([
            "-Djava.awt.headless=true",
            "-jar",
            "installer.jar",
            "--installClient",
            ".",
        ])
        .current_dir(root)
        .output()
        .map_err(|e| ZephyrError::JavaError(format!("run Forge installer: {e}")))?;
    if !output.status.success() {
        let tail = |bytes: &[u8]| {
            String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(2048)..]).into_owned()
        };
        return Err(ZephyrError::JavaError(format!(
            "Forge installer exited with {}: {}{}",
            output.status,
            tail(&output.stdout),
            tail(&output.stderr)
        )));
    }
    Ok(())
}

// Processor outputs (e.g. the patched client) are not all listed in version.json.
fn publish_libraries(source: &Path, target: &Path) -> InstallResult<()> {
    let error = |e| invalid(format!("read Forge libraries {}: {e}", source.display()));
    for entry in fs::read_dir(source).map_err(error)? {
        let entry = entry.map_err(error)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| invalid("invalid Forge library path"))?;
        let dest = child(target, &name)?;
        let path = entry.path();
        if entry.file_type().map_err(error)?.is_file() {
            copy(&path, &dest)?;
        } else if is_real_directory(&path).map_err(error)? {
            publish_libraries(&path, &dest)?;
        } else {
            return Err(invalid(format!(
                "unexpected Forge library: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn publish(
    root: &Path,
    profile: &InstallerProfile,
    libraries: &Path,
    version_json: &Path,
) -> InstallResult<Option<PathBuf>> {
    let id = &profile.version;
    let source = child(&root.join("versions"), id)?;
    let path = child(&source, &format!("{id}.json"))?;
    let bytes = fs::read(&path)
        .map_err(|e| invalid(format!("read Forge profile {}: {e}", path.display())))?;
    let staged = root.join("libraries");
    profile.verify_output(&bytes, &staged)?;
    let jar = child(&source, &format!("{id}.jar"))?;
    // The launcher prefers a local JAR over the inherited client.
    let dest = version_json.with_extension("jar");
    if dest.is_symlink() || (!jar.is_file() && dest.exists()) {
        return Err(invalid(
            "existing client JAR would override the inherited Minecraft version",
        ));
    }
    publish_libraries(&staged, libraries)?;
    let client_jar = if jar.is_file() {
        copy(&jar, &dest)?;
        Some(dest)
    } else {
        None
    };
    // The JSON is the marker used by detect_version. Publish it last, keeping Forge's ID.
    write(version_json, bytes.as_slice())?;
    Ok(client_jar)
}
