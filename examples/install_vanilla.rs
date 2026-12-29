//! 从项目根目录运行。默认将最新稳定版安装到 target 下，也可指定版本号、安装名和四个目录。
//! ```text
//! cargo run --example install_vanilla
//! cargo run --example install_vanilla -- 1.21.4
//! cargo run --example install_vanilla -- 1.21.4 生存服
//! cargo run --example install_vanilla -- 1.21.4 生存服 .minecraft/libraries .minecraft/versions/生存服/natives .minecraft/assets .minecraft/versions
//! ```

mod install;

use install::Console;
use std::{env, error::Error};
use zephyr_core::minecraft::install::install_vanilla_with_progress;
use zephyr_core::minecraft::version::get_minecraft_versions;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let progress = Console::new();
    let id = match args.next() {
        Some(id) => id
            .into_string()
            .map_err(|_| "版本号必须是有效的 UTF-8 字符串")?,
        None => {
            progress.show("正在查询最新稳定版".into());
            get_minecraft_versions()?.latest.release
        }
    };
    let name = match args.next() {
        Some(name) => name
            .into_string()
            .map_err(|_| "安装名必须是有效的 UTF-8 字符串")?,
        None => id.clone(),
    };
    let [libraries, natives, assets, versions] = install::paths(&name, args)
        .ok_or("用法 cargo run --example install_vanilla -- [版本号 [安装名 [<libraries> <natives> <assets> <versions>]]]")?;
    let version =
        install_vanilla_with_progress(&id, &name, libraries, natives, assets, versions, progress)?;
    install::print_vanilla(&version);
    Ok(())
}
