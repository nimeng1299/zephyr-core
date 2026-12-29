//! 离线识别单个 Minecraft Java 版目录，并缓存到该目录的 `.zephyr/version.json`。
//!
//! ```no_run
//! use zephyr_core::minecraft::detect::detect_version;
//!
//! # fn main() -> Result<(), zephyr_core::error::ZephyrError> {
//! if let Some(version) = detect_version(".minecraft/versions/整合包")? {
//!     println!("{:?} {:?} {:?}", version.minecraft_version, version.loader, version.loader_version);
//! }
//! # Ok(())
//! # }
//! ```

mod jar;
mod profile;

use crate::error::ZephyrError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tempfile::NamedTempFile;

/// 识别到的主要加载器。独立使用 OptiFine 时也会标出。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LoaderType {
    Vanilla,
    Forge,
    NeoForge,
    Fabric,
    Quilt,
    LiteLoader,
    OptiFine,
    Unknown,
}

/// 本地版本信息。无法从文件确认的版本号为 `None`。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DetectedVersion {
    /// 当前版本目录的绝对路径。旧缓存缺少此字段时会自动补齐。
    #[serde(default)]
    pub path: PathBuf,
    /// 启动器配置 ID，允许与目录名、游戏版本号不同。仅有 JAR 时使用客户端 ID。
    pub id: String,
    /// 基础游戏版本，如 `1.20.1` 或 `25w01a`。
    pub minecraft_version: Option<String>,
    pub loader: LoaderType,
    /// 例如 Forge 的 `47.2.0`。原版没有加载器版本。
    pub loader_version: Option<String>,
    /// 启动器 JSON 中的 `type`，如 `release` 或 `snapshot`。
    pub version_type: Option<String>,
}

/// 只检查 `<目录名>.json` 和 `<目录名>.jar`，不递归搜索，也不联网。
///
/// 命中缓存时只核对文件名、大小及修改时间，不再解析源文件。
/// 无法识别、路径不存在或不是目录时返回 `Ok(None)`。读写失败时返回错误。
pub fn detect_version(directory: impl AsRef<Path>) -> Result<Option<DetectedVersion>, ZephyrError> {
    let directory = directory.as_ref();
    detect(directory).map_err(|e| {
        ZephyrError::MinecraftError(format!("detect version in {}: {e}", directory.display()))
    })
}

const CACHE_SCHEMA: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Cache {
    schema: u32,
    sources: Sources,
    version: DetectedVersion,
}

impl Cache {
    fn load(dir: &Path, sources: &Sources) -> Option<Self> {
        let path = dir.join("version.json");
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > 1024 * 1024 {
            return None;
        }
        let cache: Self = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (cache.schema == CACHE_SCHEMA
            && &cache.sources == sources
            && !cache.version.id.trim().is_empty())
        .then_some(cache)
    }

    fn save(&self, dir: &Path) -> io::Result<()> {
        if let Err(e) = fs::create_dir(dir)
            && (e.kind() != io::ErrorKind::AlreadyExists || !is_cache_directory(dir)?)
        {
            return Err(io::Error::new(e.kind(), format!("{}: {e}", dir.display())));
        }
        // Publish complete JSON even when several workers detect the same version.
        let mut temp = NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
        temp.persist(dir.join("version.json"))?;
        Ok(())
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Sources {
    name: String,
    json: Option<Stamp>,
    jar: Option<Stamp>,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Stamp {
    size: u64,
    modified: SystemTime,
}

impl Sources {
    fn find(directory: &Path, name: &str) -> io::Result<Self> {
        let mut sources = Self {
            name: name.to_owned(),
            json: None,
            jar: None,
        };
        // Compare the actual names even on case-insensitive file systems.
        let json = format!("{name}.json");
        let jar = format!("{name}.jar");
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let filename = entry.file_name();
            let target = if filename == json.as_str() {
                &mut sources.json
            } else if filename == jar.as_str() {
                &mut sources.jar
            } else {
                continue;
            };
            let meta = entry.metadata()?;
            if meta.is_file() {
                *target = Some(Stamp {
                    size: meta.len(),
                    modified: meta.modified()?,
                });
            }
        }
        Ok(sources)
    }

    fn inspect(&self, directory: &Path) -> io::Result<Option<DetectedVersion>> {
        let name = &self.name;
        let json = match &self.json {
            Some(stamp) if stamp.size <= 8 * 1024 * 1024 => {
                let bytes = fs::read(directory.join(format!("{name}.json")))?;
                let data = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
                serde_json::from_slice(data).ok()
            }
            _ => None,
        };
        let mut version = json
            .as_ref()
            .and_then(|root| profile::identify(root, directory));
        if self.jar.is_some()
            && version
                .as_ref()
                .is_none_or(|v| v.minecraft_version.is_none())
            && let Some(id) = jar::client_version(&directory.join(format!("{name}.jar")))?
        {
            match &mut version {
                Some(info) => info.minecraft_version = Some(id),
                None => {
                    version = Some(DetectedVersion {
                        path: directory.to_owned(),
                        id: id.clone(),
                        minecraft_version: Some(id),
                        loader: LoaderType::Vanilla,
                        loader_version: None,
                        version_type: None,
                    })
                }
            }
        }
        Ok(version)
    }
}

fn detect(directory: &Path) -> io::Result<Option<DetectedVersion>> {
    if !directory.try_exists()? || !directory.is_dir() {
        return Ok(None);
    }
    // Resolve "." and ".." while retaining the requested name for an aliased directory.
    let directory = if directory.file_name().is_none() {
        directory.canonicalize()?
    } else {
        std::path::absolute(directory)?
    };
    let Some(name) = directory.file_name().and_then(|s| s.to_str()) else {
        return Ok(None);
    };
    let sources = Sources::find(&directory, name)?;
    if sources.json.is_none() && sources.jar.is_none() {
        return Ok(None);
    }

    let dir = directory.join(".zephyr");
    if is_cache_directory(&dir)?
        && let Some(mut cache) = Cache::load(&dir, &sources)
    {
        if cache.version.path != directory {
            cache.version.path = directory;
            cache.save(&dir)?;
        }
        return Ok(Some(cache.version));
    }

    let Some(version) = sources.inspect(&directory)? else {
        return Ok(None);
    };
    let cache = Cache {
        schema: CACHE_SCHEMA,
        sources,
        version,
    };
    cache.save(&dir)?;
    Ok(Some(cache.version))
}

// A pre-existing link or Windows junction must not redirect our writes.
fn is_cache_directory(path: &Path) -> io::Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    let linked = std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0;
    #[cfg(not(windows))]
    let linked = meta.is_symlink();
    Ok(meta.is_dir() && !linked)
}
