//! 默认逐个检测 target/versions 下的直接子目录，也可指定单个版本目录。
//! ```text
//! cargo run --example detect_version
//! cargo run --example detect_version -- .minecraft/versions/1.21.4
//! ```

use std::{env, error::Error, fs, path::Path};
use zephyr_core::minecraft::detect::detect_version;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, None) => scan_versions(&Path::new("target").join("versions")),
        (Some(directory), None) => print_version(Path::new(&directory), false),
        _ => Err("用法 cargo run --example detect_version -- [版本目录]".into()),
    }
}

fn scan_versions(root: &Path) -> Result<(), Box<dyn Error>> {
    let mut directories = Vec::new();
    if root.try_exists()? {
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                directories.push(entry.path());
            }
        }
    }
    if directories.is_empty() {
        println!("{} 下没有可检测的文件夹", root.display());
        return Ok(());
    }

    directories.sort_unstable();
    let mut failed = 0;
    for directory in directories {
        if let Err(error) = print_version(&directory, true) {
            eprintln!("{error}");
            failed += 1;
        }
    }
    if failed > 0 {
        return Err(format!("有 {failed} 个文件夹检测失败").into());
    }
    Ok(())
}

fn print_version(directory: &Path, show_path: bool) -> Result<(), Box<dyn Error>> {
    match detect_version(directory)? {
        Some(version) => {
            if show_path {
                println!("[{}]", directory.display());
            }
            println!("{}", serde_json::to_string_pretty(&version)?);
        }
        None => println!("未识别到 Minecraft Java 版，目录为 {}", directory.display()),
    }
    Ok(())
}
