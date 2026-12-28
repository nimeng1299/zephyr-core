//! 从项目根目录运行
//! ```text
//! cargo run --example install_vanilla -- 1.21.4 .minecraft/libraries .minecraft/versions/1.21.4/natives .minecraft/assets .minecraft/versions/1.21.4
//! ```

use std::{env, error::Error};
use steppe::{Progress, Step};
use zephyr_core::minecraft::install::install_vanilla_with_progress;

struct Console;

impl Progress for Console {
    fn update(&self, step: impl Step) {
        println!("[{}/{}] {}", step.current(), step.total(), step.name());
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [id, libraries, natives, assets, game] = args.as_slice() else {
        return Err("用法 cargo run --example install_vanilla -- <版本号> <libraries> <natives> <assets> <游戏目录>".into());
    };
    let version = install_vanilla_with_progress(
        id.to_str().ok_or("版本号必须是有效的 UTF-8 字符串")?,
        libraries,
        natives,
        assets,
        game,
        Console,
    )?;
    println!("版本信息 {}", version.version_json.display());
    println!("客户端   {}", version.client_jar.display());
    println!("资源索引 {}", version.asset_index.display());
    Ok(())
}
