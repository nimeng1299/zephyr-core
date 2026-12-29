//! 使用离线测试账户 Alex 启动指定的本地版本。
//! ```text
//! cargo run --example launch_minecraft -- java target/versions/生存服
//! ```

use std::{env, error::Error, path::PathBuf};
use zephyr_core::account::Account;
use zephyr_core::minecraft::{detect::detect_version, launch::launch_minecraft};

fn main() -> Result<(), Box<dyn Error>> {
    const USAGE: &str = "用法 cargo run --example launch_minecraft -- <Java 路径> <版本目录> [<libraries> <natives> <assets>]";
    let mut args = env::args_os().skip(1).map(PathBuf::from);
    let java = args.next().ok_or(USAGE)?;
    let directory = args.next().ok_or(USAGE)?;
    if !matches!(args.len(), 0 | 3) {
        return Err(USAGE.into());
    }
    let version = detect_version(&directory)?
        .ok_or_else(|| format!("未识别到 Minecraft Java 版，目录为 {}", directory.display()))?;
    let (libraries, natives, assets) = match (args.next(), args.next(), args.next()) {
        (Some(libraries), Some(natives), Some(assets)) => (libraries, natives, assets),
        _ => {
            let root = version
                .path
                .parent()
                .and_then(|p| p.parent())
                .ok_or("无法推断安装根目录")?;
            (
                root.join("libraries"),
                version.path.join("natives"),
                root.join("assets"),
            )
        }
    };
    let mut game = launch_minecraft(
        java,
        &version,
        &Account::test_user()?,
        libraries,
        natives,
        assets,
    )?;
    println!("游戏进程 {}", game.child.id());
    println!("启动日志 {}", game.log_path.display());
    let status = game.child.wait()?;
    if !status.success() {
        return Err(format!(
            "游戏异常退出（{status}），请查看 {}",
            game.log_path.display()
        )
        .into());
    }
    Ok(())
}
