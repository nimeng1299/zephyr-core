//! 安装指定的 Minecraft 和 Forge 客户端。
//! ```text
//! cargo run --example install_forge -- 1.20.1 47.2.0
//! cargo run --example install_forge -- 1.20.1 1.20.1-47.2.0 生存服 java
//! ```

mod install;

use std::{env, error::Error, path::PathBuf};
use zephyr_core::minecraft::install::install_forge_with_progress;

fn main() -> Result<(), Box<dyn Error>> {
    const USAGE: &str = "用法 cargo run --example install_forge -- <Minecraft 版本> <Forge 版本> [安装名 [Java 路径 [<libraries> <natives> <assets> <versions>]]]";
    let mut args = env::args_os().skip(1);
    let minecraft = args.next().ok_or(USAGE)?.into_string().map_err(|_| USAGE)?;
    let forge = args.next().ok_or(USAGE)?.into_string().map_err(|_| USAGE)?;
    let name = match args.next() {
        Some(name) => name.into_string().map_err(|_| USAGE)?,
        None => {
            let build = forge
                .strip_prefix(&format!("{minecraft}-"))
                .unwrap_or(&forge);
            format!("{minecraft}-forge-{build}")
        }
    };
    let java = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| "java".into());
    let [libraries, natives, assets, versions] = install::paths(&name, args).ok_or(USAGE)?;
    let result = install_forge_with_progress(
        &minecraft,
        &forge,
        &name,
        java,
        libraries,
        natives,
        assets,
        versions,
        install::Console::new(),
    )?;
    install::print_vanilla(&result.vanilla);
    println!("Forge 配置 {}", result.version_json.display());
    println!("Forge ID   {}", result.profile_id);
    Ok(())
}
