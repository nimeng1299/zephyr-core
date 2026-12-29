//! 从项目根目录运行。默认将最新稳定版安装到 target 下，也可指定版本号、安装名和四个目录。
//! ```text
//! cargo run --example install_vanilla
//! cargo run --example install_vanilla -- 1.21.4
//! cargo run --example install_vanilla -- 1.21.4 生存服
//! cargo run --example install_vanilla -- 1.21.4 生存服 .minecraft/libraries .minecraft/versions/生存服/natives .minecraft/assets .minecraft/versions
//! ```

use indicatif::{ProgressBar, ProgressDrawTarget, ProgressFinish, ProgressStyle};
use std::{env, error::Error, path::PathBuf, time::Duration};
use steppe::{Progress, Step};
use zephyr_core::minecraft::install::install_vanilla_with_progress;
use zephyr_core::minecraft::version::get_minecraft_versions;

struct Console {
    bar: ProgressBar,
}

impl Console {
    fn new() -> Self {
        let style = ProgressStyle::with_template(
            "{spinner:.cyan} [{elapsed_precise}] [{wide_bar:.cyan/blue}] {msg:26}",
        )
        .unwrap();
        let bar = ProgressBar::with_draw_target(None, ProgressDrawTarget::stdout())
            .with_style(style)
            .with_message("准备安装")
            .with_finish(ProgressFinish::Abandon);
        if !bar.is_hidden() {
            // 等待网络请求或解压时也持续刷新动画和用时。
            bar.enable_steady_tick(Duration::from_millis(100));
        }
        Self { bar }
    }

    fn show(&self, message: String) {
        if self.bar.is_hidden() {
            println!("{message}");
        }
        self.bar.set_message(message);
    }
}

impl Progress for Console {
    fn update(&self, step: impl Step) {
        let (current, total) = (step.current(), step.total());
        if self.bar.length() != Some(total) {
            self.bar.set_length(total);
        }
        self.bar.set_position(current);
        self.show(format!("[{current}/{total}] {}", step.name()));
        if current == total {
            self.bar.finish();
        }
    }
}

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
    let mut paths: Vec<_> = args.map(PathBuf::from).collect();
    if paths.is_empty() {
        let versions = PathBuf::from("target/versions");
        paths = vec![
            "target/libraries".into(),
            versions.join(&name).join("natives"),
            "target/assets".into(),
            versions,
        ];
    }
    let [libraries, natives, assets, versions] = paths.as_slice() else {
        return Err("用法 cargo run --example install_vanilla -- [版本号 [安装名 [<libraries> <natives> <assets> <versions>]]]".into());
    };
    let version =
        install_vanilla_with_progress(&id, &name, libraries, natives, assets, versions, progress)?;
    println!("版本信息 {}", version.version_json.display());
    println!("客户端   {}", version.client_jar.display());
    println!("资源索引 {}", version.asset_index.display());
    if !version.failed_downloads.is_empty() {
        eprintln!(
            "已跳过 {} 个下载失败的文件，可重新运行同一命令补齐。",
            version.failed_downloads.len()
        );
        for (path, reason) in &version.failed_downloads {
            eprintln!("  {}  {reason}", path.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use steppe::VariableNameStep;

    #[test]
    fn batch_updates_keep_the_stage_open_until_installation_finishes() {
        let progress = Console {
            bar: ProgressBar::hidden(),
        };
        for count in [64, 128] {
            let name = format!("assets {count}/128");
            progress.update(VariableNameStep::<()>::new(&name, 6, 7));
            assert_eq!(progress.bar.message(), format!("[6/7] {name}"));
            assert_eq!(progress.bar.position(), 6);
            assert_eq!(progress.bar.length(), Some(7));
            assert!(!progress.bar.is_finished());
        }

        progress.update(VariableNameStep::<()>::new("installed", 7, 7));
        assert!(progress.bar.is_finished());
        assert_eq!(progress.bar.position(), 7);
    }
}
