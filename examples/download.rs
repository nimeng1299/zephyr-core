//! 运行 `cargo run --example download`，从 DevLab 下载 8 × 10 MiB 和 2 × 1 MiB 的 ZIP 文件。
//! 每个任务显示独立的进度条，下载完成后立即校验大小并删除文件。
//! 文件列表：<https://devlab.itlibra.com/zh/files/zip/>

#[path = "download/progress.rs"]
mod progress;

use std::fs;
use std::path::Path;
use std::time::Duration;

use progress::DownloadBars;
use zephyr_core::api::download::{DownloadError, DownloadPool, DownloadResult, DownloadSettings};

const LARGE_URL: &str = "https://devlab.itlibra.com/files/zip/zip-10mb.zip";
const SMALL_URL: &str = "https://devlab.itlibra.com/files/zip/zip-1mb.zip";
const MIB: u64 = 1024 * 1024;
const LARGE_FILES: usize = 8;
const SMALL_FILES: usize = 2;
const OUTPUT_DIR: &str = "target/download-example/devlab";

fn main() -> Result<(), DownloadError> {
    // 单独创建本次运行的目录，避免覆盖或删除其他文件。
    let dir = Path::new(OUTPUT_DIR).join(std::process::id().to_string());
    fs::create_dir_all(OUTPUT_DIR)?;
    fs::create_dir(&dir)?;
    let result = download(&dir);
    let cleanup = fs::remove_dir(&dir);
    result?;
    cleanup?;
    Ok(())
}

fn download(dir: &Path) -> Result<(), DownloadError> {
    let settings = DownloadSettings::new().with_timeout(Duration::from_secs(120));
    let pool = DownloadPool::with_settings_and_progress(settings, DownloadBars::new());

    for i in 1..=LARGE_FILES {
        // 只让第 4 个任务的回调持有共享队列，校验通过后再追加任务。
        let append_to = (i == LARGE_FILES / 2).then(|| (pool.clone(), dir.to_owned()));
        pool.add_file_task(
            LARGE_URL,
            dir.join(format!("zip-10mb-{i}.zip")),
            move |file| -> Result<(), String> {
                check_and_remove(file, 10 * MIB)?;
                if let Some((queue, dir)) = append_to {
                    add_small_files(&queue, &dir);
                }
                Ok(())
            },
        );
    }

    // 同一次同步调用会继续处理追加到队尾的任务。
    println!("从 DevLab 下载 {} 个 10 MiB 文件", pool.pending_tasks());
    let results = pool.download()?;
    assert_eq!(results.len(), LARGE_FILES + SMALL_FILES);

    let total: u64 = results.iter().map(|file| file.bytes_downloaded).sum();
    println!(
        "完成 {} 个文件，共 {} MiB，已全部校验并删除",
        results.len(),
        total / MIB
    );
    Ok(())
}

fn add_small_files(pool: &DownloadPool<DownloadBars>, dir: &Path) {
    for i in 1..=SMALL_FILES {
        pool.add_file_task(SMALL_URL, dir.join(format!("zip-1mb-{i}.zip")), |file| {
            check_and_remove(file, MIB)
        });
    }
    println!(
        "已追加 {SMALL_FILES} 个 1 MiB 任务，队列中还有 {} 个任务",
        pool.pending_tasks()
    );
}

fn check_and_remove(file: &DownloadResult, expected: u64) -> Result<(), String> {
    let path = file.path().ok_or("文件任务缺少保存路径")?;
    let actual = file.bytes_downloaded;
    let result = if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "{} 应为 {expected} 字节，实际为 {actual} 字节",
            file.url
        ))
    };
    // 即使大小不符也清理本次下载，避免保留无效的 ZIP。
    fs::remove_file(path).map_err(|error| format!("删除 {} 失败，{error}", path.display()))?;
    result
}

#[test]
fn removes_download_even_when_size_check_fails() {
    use zephyr_core::api::download::DownloadOutput;

    let path = std::env::temp_dir().join(format!("zephyr-check-{}.zip", std::process::id()));
    let file = DownloadResult {
        id: 0,
        url: SMALL_URL.into(),
        output: DownloadOutput::File(path.clone()),
        bytes_downloaded: 0,
    };
    for expected in [0, MIB] {
        fs::File::create_new(&path).unwrap();
        assert_eq!(check_and_remove(&file, expected).is_ok(), expected == 0);
        assert!(!path.try_exists().unwrap());
    }
}
