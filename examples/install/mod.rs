use indicatif::{ProgressBar, ProgressDrawTarget, ProgressFinish, ProgressStyle};
use std::{ffi::OsString, path::PathBuf, time::Duration};
use steppe::{Progress, Step};
use zephyr_core::minecraft::install::InstalledVersion;

pub struct Console {
    bar: ProgressBar,
}

impl Console {
    pub fn new() -> Self {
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

    pub fn show(&self, message: String) {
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

pub fn paths(name: &str, args: impl Iterator<Item = OsString>) -> Option<[PathBuf; 4]> {
    let paths: Vec<_> = args.map(PathBuf::from).collect();
    if paths.is_empty() {
        let versions = PathBuf::from("target/versions");
        return Some([
            "target/libraries".into(),
            versions.join(name).join("natives"),
            "target/assets".into(),
            versions,
        ]);
    }
    paths.try_into().ok()
}

pub fn print_vanilla(version: &InstalledVersion) {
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
