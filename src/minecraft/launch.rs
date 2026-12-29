//! 使用本地版本配置启动 Minecraft Java 版。
//!
//! ```no_run
//! use zephyr_core::account::Account;
//! use zephyr_core::minecraft::{detect::detect_version, launch::launch_minecraft};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let version = detect_version("target/versions/生存服")?.ok_or("未识别到版本")?;
//! let account = Account::test_user()?;
//! let mut game = launch_minecraft(
//!     "java", &version, &account, "target/libraries", version.path.join("natives"), "target/assets",
//! )?;
//! println!("日志 {}", game.log_path.display());
//! println!("退出状态 {}", game.child.wait()?);
//! # Ok(())
//! # }
//! ```

mod arguments;
mod profile;

#[cfg(test)]
mod tests;

use super::{detect::DetectedVersion, invalid, paths::ensure_directory};
use crate::account::Account;
use crate::error::ZephyrError;
use crate::java::version::{get_java_version, java_executable_path};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 已启动的游戏进程。调用方可以等待退出、查询状态或终止进程。
#[derive(Debug)]
pub struct MinecraftProcess {
    pub child: Child,
    /// 同时接收 Java 标准输出和标准错误的文件，启动后即可读取。
    pub log_path: PathBuf,
}

/// 从版本目录的同名 JSON 读取启动参数，以该目录作为游戏工作目录。
/// Java 可传可执行文件、JDK 目录或 PATH 中的 `java`。其余目录与安装时一致。
///
/// 创建进程后立即返回。游戏初始化或运行失败时检查 `child.wait()` 和
/// `.zephyr/logs/<Unix 毫秒>.log`。只应启动可信的本地版本。
pub fn launch_minecraft(
    java: impl AsRef<Path>,
    version: &DetectedVersion,
    account: &Account,
    libraries: impl AsRef<Path>,
    natives: impl AsRef<Path>,
    assets: impl AsRef<Path>,
) -> Result<MinecraftProcess, ZephyrError> {
    let dirs = Directories {
        game: absolute(&version.path)?,
        libraries: absolute(libraries.as_ref())?,
        natives: absolute(natives.as_ref())?,
        assets: absolute(assets.as_ref())?,
    };
    let profile = profile::load(&dirs.game)?;
    let args = arguments::build(&profile, version, account, &dirs)?;
    let java = java.as_ref();
    if java.as_os_str().is_empty() {
        return Err(ZephyrError::JavaError("Java path cannot be empty".into()));
    }
    let mut executable = java_executable_path(java);
    // Resolve a relative executable before changing the child's working directory.
    if executable.components().count() > 1 || executable.is_file() {
        executable = absolute(&executable)?;
    }
    if let Some(required) = profile.java_version {
        let runtime = get_java_version(&executable)?;
        if runtime.major < required.major_version {
            return Err(ZephyrError::JavaError(format!(
                "{} requires Java {} or newer, found {} at {}",
                version.id,
                required.major_version,
                runtime,
                executable.display()
            )));
        }
    }

    let (log_path, log) = create_log(&dirs.game)
        .map_err(|e| invalid(format!("create launch log in {}: {e}", dirs.game.display())))?;
    let stderr = log
        .try_clone()
        .map_err(|e| invalid(format!("{}: {e}", log_path.display())))?;
    let child = Command::new(&executable)
        .args(args)
        .current_dir(&dirs.game)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(stderr)
        .spawn()
        .map_err(|e| ZephyrError::JavaError(format!("launch {}: {e}", executable.display())))?;
    Ok(MinecraftProcess { child, log_path })
}

struct Directories {
    game: PathBuf,
    libraries: PathBuf,
    natives: PathBuf,
    assets: PathBuf,
}

fn absolute(path: &Path) -> Result<PathBuf, ZephyrError> {
    std::path::absolute(path).map_err(|e| invalid(format!("{}: {e}", path.display())))
}

fn create_log(game: &Path) -> io::Result<(PathBuf, File)> {
    let cache = game.join(".zephyr");
    ensure_directory(&cache)?;
    let logs = cache.join("logs");
    ensure_directory(&logs)?;
    // Atomic creation also protects logs when two launchers start in the same millisecond.
    loop {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_millis();
        let path = logs.join(format!("{millis}.log"));
        match File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => return Err(e),
        }
    }
}
