//! 列出所有 Forge 构建，也可传入一个 Minecraft 版本号进行筛选。
//! ```text
//! cargo run --example list_forge_versions
//! cargo run --example list_forge_versions -- 1.20.1
//! ```

use std::{env, error::Error};
use zephyr_core::minecraft::version::get_forge_versions;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let minecraft = args.next();
    if args.next().is_some() {
        return Err("用法 cargo run --example list_forge_versions -- [Minecraft 版本号]".into());
    }

    for version in get_forge_versions()?.versions {
        if minecraft
            .as_ref()
            .is_none_or(|id| id == &version.minecraft_version)
        {
            println!("{}", version.maven_version);
        }
    }
    Ok(())
}
